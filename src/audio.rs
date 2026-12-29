use std::{
    collections::BTreeMap,
    io::{self, Read, Seek, SeekFrom},
    sync::Mutex,
    time::Duration,
};

use reqwest::{Client, Response, Url, header::CONTENT_TYPE};
use tokio::{
    sync::mpsc::{self, Receiver, Sender, UnboundedReceiver, UnboundedSender},
    task::JoinHandle,
    time::timeout,
};

use crate::AppResult;

const READ_TIMEOUT: Duration = Duration::from_secs(12);
const PLAYLIST_LIMIT: usize = 512 * 1024;
const PLAYLIST_DEPTH_LIMIT: usize = 4;
const BUFFERED_CHUNKS: usize = 8;

pub struct StreamPlayback {
    pub reader: StreamReader,
    pub forwarder: JoinHandle<AppResult<()>>,
    pub metadata: UnboundedReceiver<String>,
    pub url: Url,
}

pub struct StreamReader {
    receiver: Mutex<Receiver<Result<Vec<u8>, String>>>,
    chunk: Vec<u8>,
    offset: usize,
}

impl Read for StreamReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }

        while self.offset == self.chunk.len() {
            let result = match self.receiver.lock() {
                Ok(mut receiver) => receiver.blocking_recv(),
                Err(_) => return Err(io::Error::other("Audio stream buffer became unavailable.")),
            };
            match result {
                Some(Ok(chunk)) => {
                    self.chunk = chunk;
                    self.offset = 0;
                }
                Some(Err(message)) => {
                    return Err(io::Error::new(io::ErrorKind::Other, message));
                }
                None => return Ok(0),
            }
        }

        let count = output.len().min(self.chunk.len() - self.offset);
        output[..count].copy_from_slice(&self.chunk[self.offset..self.offset + count]);
        self.offset += count;
        Ok(count)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Live radio streams cannot be seeked",
        ))
    }
}

pub async fn open_stream(client: &Client, mut url: Url) -> AppResult<StreamPlayback> {
    let mut response = None;

    for _ in 0..PLAYLIST_DEPTH_LIMIT {
        let next = request(client, &url).await?.error_for_status()?;
        url = next.url().clone();

        if is_hls(&url, &next) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HLS playlists are not supported yet.",
            )
            .into());
        }

        if is_playlist(&url, &next) {
            let text = read_playlist(next).await?;
            url = parse_playlist(&url, &text)?;
            continue;
        }

        response = Some(next);
        break;
    }

    let mut response = response.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Playlist nesting exceeds the supported limit.",
        )
    })?;
    let metadata_interval = response
        .headers()
        .get("icy-metaint")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|interval| *interval > 0);
    let mut stripper = IcyStripper::new(metadata_interval);
    let (metadata_sender, metadata) = mpsc::unbounded_channel();
    let first_chunk = next_chunk(&mut response).await?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Station returned no audio data.",
        )
    })?;
    let first_chunk = stripper.process(&first_chunk, &metadata_sender);
    let stream_url = response.url().clone();
    let (sender, receiver) = mpsc::channel(BUFFERED_CHUNKS);
    sender
        .send(Ok(first_chunk))
        .await
        .map_err(|_| io::Error::other("Audio decoder stopped before playback started."))?;

    let forwarder = tokio::spawn(forward_stream(response, sender, stripper, metadata_sender));
    Ok(StreamPlayback {
        reader: StreamReader {
            receiver: Mutex::new(receiver),
            chunk: Vec::new(),
            offset: 0,
        },
        forwarder,
        metadata,
        url: stream_url,
    })
}

async fn request(client: &Client, url: &Url) -> AppResult<Response> {
    match timeout(
        READ_TIMEOUT,
        client.get(url.clone()).header("Icy-MetaData", "1").send(),
    )
    .await
    {
        Ok(result) => Ok(result?),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station did not respond before the connection timed out.",
        )
        .into()),
    }
}

async fn next_chunk(response: &mut Response) -> AppResult<Option<Vec<u8>>> {
    match timeout(READ_TIMEOUT, response.chunk()).await {
        Ok(result) => Ok(result?.map(|chunk| chunk.to_vec())),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Station stopped sending data (12-second read timeout).",
        )
        .into()),
    }
}

async fn read_playlist(mut response: Response) -> AppResult<String> {
    let mut body = Vec::new();
    while let Some(chunk) = next_chunk(&mut response).await? {
        if body.len() + chunk.len() > PLAYLIST_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Playlist is larger than the 512 KiB limit.",
            )
            .into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(body)?)
}

async fn forward_stream(
    mut response: Response,
    sender: Sender<Result<Vec<u8>, String>>,
    mut stripper: IcyStripper,
    metadata_sender: UnboundedSender<String>,
) -> AppResult<()> {
    loop {
        match next_chunk(&mut response).await {
            Ok(Some(chunk)) => {
                let audio = stripper.process(&chunk, &metadata_sender);
                if sender.send(Ok(audio)).await.is_err() {
                    return Ok(());
                }
            }
            Ok(None) => return Ok(()),
            Err(error) => {
                let message = error.to_string();
                let _ = sender.send(Err(message.clone())).await;
                return Err(io::Error::other(message).into());
            }
        }
    }
}

struct IcyStripper {
    interval: usize,
    state: IcyState,
    metadata: Vec<u8>,
}

#[derive(Clone, Copy)]
enum IcyState {
    Audio(usize),
    MetadataLength,
    Metadata(usize),
}

impl IcyStripper {
    fn new(interval: Option<usize>) -> Self {
        let interval = interval.unwrap_or(usize::MAX);
        Self {
            interval,
            state: IcyState::Audio(interval),
            metadata: Vec::new(),
        }
    }

    fn process(&mut self, input: &[u8], metadata_sender: &UnboundedSender<String>) -> Vec<u8> {
        let mut audio = Vec::with_capacity(input.len());
        let mut offset = 0;
        while offset < input.len() {
            match self.state {
                IcyState::Audio(0) => self.state = IcyState::MetadataLength,
                IcyState::Audio(remaining) => {
                    let count = remaining.min(input.len() - offset);
                    audio.extend_from_slice(&input[offset..offset + count]);
                    offset += count;
                    self.state = IcyState::Audio(remaining - count);
                }
                IcyState::MetadataLength => {
                    let metadata_length = usize::from(input[offset]) * 16;
                    offset += 1;
                    self.metadata.clear();
                    self.state = if metadata_length == 0 {
                        IcyState::Audio(self.interval)
                    } else {
                        IcyState::Metadata(metadata_length)
                    };
                }
                IcyState::Metadata(remaining) => {
                    let count = remaining.min(input.len() - offset);
                    self.metadata
                        .extend_from_slice(&input[offset..offset + count]);
                    offset += count;
                    if count == remaining {
                        if let Some(title) = parse_icy_title(&self.metadata) {
                            let _ = metadata_sender.send(title);
                        }
                        self.metadata.clear();
                        self.state = IcyState::Audio(self.interval);
                    } else {
                        self.state = IcyState::Metadata(remaining - count);
                    }
                }
            }
        }
        audio
    }
}

fn parse_icy_title(metadata: &[u8]) -> Option<String> {
    let metadata = String::from_utf8_lossy(metadata);
    metadata.split(';').find_map(|field| {
        let (key, value) = field.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("StreamTitle") {
            return None;
        }
        let title = value
            .trim()
            .trim_matches('\0')
            .trim()
            .trim_matches(['\'', '"'])
            .trim()
            .to_owned();
        (!title.is_empty()).then_some(title)
    })
}

fn is_playlist(url: &Url, response: &Response) -> bool {
    let extension = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();

    matches!(extension.as_deref(), Some("m3u" | "pls" | "m3u8"))
        || content_type.contains("mpegurl")
        || content_type.contains("scpls")
}

fn is_hls(url: &Url, response: &Response) -> bool {
    let extension = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.eq_ignore_ascii_case("m3u8"))
        .unwrap_or(false);
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    extension || content_type.contains("vnd.apple.mpegurl")
}

fn parse_playlist(base: &Url, text: &str) -> AppResult<Url> {
    if text
        .lines()
        .any(|line| line.trim_start().starts_with("#EXT-X-"))
    {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "HLS playlists are not supported yet.",
        )
        .into());
    }

    let mut pls_files = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if let Some(index) = key
                .strip_prefix("File")
                .and_then(|index| index.parse::<usize>().ok())
            {
                pls_files.insert(index, value.trim());
            }
        }
    }

    let first_pls = pls_files.into_values().next();
    let first_m3u = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'));

    let entry = first_pls
        .or(first_m3u)
        .filter(|entry| !entry.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Playlist contains no station URL.",
            )
        })?;
    Ok(base.join(entry)?)
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::{IcyStripper, parse_playlist};
    use reqwest::Url;

    #[test]
    fn m3u_uses_first_station_and_resolves_relative_urls() {
        let base = Url::parse("https://radio.example/lists/stations.m3u").unwrap();
        let station = parse_playlist(
            &base,
            "#EXTM3U\n#News\n../live.mp3\nhttps://other.example/audio",
        )
        .unwrap();
        assert_eq!(station.as_str(), "https://radio.example/live.mp3");
    }

    #[test]
    fn pls_uses_lowest_file_index() {
        let base = Url::parse("https://radio.example/list.pls").unwrap();
        let station = parse_playlist(
            &base,
            "[playlist]\nFile2=https://radio.example/two\nFile1=one.mp3\nNumberOfEntries=2",
        )
        .unwrap();
        assert_eq!(station.as_str(), "https://radio.example/one.mp3");
    }

    #[test]
    fn hls_is_not_mistaken_for_an_audio_playlist() {
        let base = Url::parse("https://radio.example/live.m3u8").unwrap();
        assert_eq!(
            parse_playlist(&base, "#EXTM3U\n#EXT-X-VERSION:3\nsegment.ts")
                .unwrap_err()
                .to_string(),
            "HLS playlists are not supported yet."
        );
    }

    #[test]
    fn icy_metadata_is_removed_and_title_survives_chunk_boundaries() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut stripper = IcyStripper::new(Some(4));
        let first = stripper.process(b"ABCD\x02StreamTi", &sender);
        let second = stripper.process(b"tle='Now Playing';\0\0\0\0\0\0EFGH", &sender);

        assert_eq!(first, b"ABCD");
        assert_eq!(second, b"EFGH");
        assert_eq!(receiver.try_recv().unwrap(), "Now Playing");
    }
}
