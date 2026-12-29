use std::{
    io,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use bevy::log::error;
use bevy::prelude::*;
use reqwest::{Client, Url};
use rodio::{Player, decoder::Decoder, stream::DeviceSinkBuilder};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::{AppResult, USER_AGENT, audio, saved::SavedStations, stations::Station};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackPhase {
    #[default]
    Idle,
    Connecting,
    Playing,
    Failed,
}

#[derive(Resource)]
pub struct PlaybackState {
    pub phase: PlaybackPhase,
    pub station: Option<Station>,
    pub metadata: Option<String>,
    pub message: String,
    pub volume: f32,
    pub available: bool,
    generation: u64,
    commands: UnboundedSender<PlaybackCommand>,
    events: Mutex<UnboundedReceiver<PlaybackEvent>>,
}

enum PlaybackCommand {
    Play { station: Station, generation: u64 },
    Stop { generation: u64 },
    Volume(f32),
}

enum PlaybackEvent {
    Connecting { station: Station, generation: u64 },
    Started { station: Station, generation: u64 },
    Metadata { title: String, generation: u64 },
    Ended { generation: u64 },
    Failed { message: String, generation: u64 },
    Unavailable(String),
}

impl PlaybackState {
    pub fn play(&mut self, station: Station) {
        self.generation = self.generation.wrapping_add(1);
        self.phase = PlaybackPhase::Connecting;
        self.station = Some(station.clone());
        self.metadata = None;
        self.message = format!("Connecting to {}…", station.name);
        if self
            .commands
            .send(PlaybackCommand::Play {
                station,
                generation: self.generation,
            })
            .is_err()
        {
            self.phase = PlaybackPhase::Failed;
            self.message = "The audio service is unavailable.".to_owned();
        }
    }

    pub fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.phase = PlaybackPhase::Idle;
        self.station = None;
        self.metadata = None;
        self.message = "Playback stopped.".to_owned();
        if self
            .commands
            .send(PlaybackCommand::Stop {
                generation: self.generation,
            })
            .is_err()
        {
            self.phase = PlaybackPhase::Failed;
            self.message = "The audio service is unavailable.".to_owned();
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if self
            .commands
            .send(PlaybackCommand::Volume(self.volume))
            .is_err()
        {
            self.phase = PlaybackPhase::Failed;
            self.message = "The audio service is unavailable.".to_owned();
        }
    }
}

pub fn start_service(mut commands: Commands) {
    let (command_sender, command_receiver) = mpsc::unbounded_channel();
    let (event_sender, event_receiver) = mpsc::unbounded_channel();
    commands.insert_resource(PlaybackState {
        phase: PlaybackPhase::Idle,
        station: None,
        metadata: None,
        message: "Choose a station to start listening.".to_owned(),
        volume: 0.72,
        available: true,
        generation: 0,
        commands: command_sender,
        events: Mutex::new(event_receiver),
    });

    if let Err(error) = thread::Builder::new()
        .name("airglobe-audio".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = event_sender.send(PlaybackEvent::Unavailable(format!(
                        "Could not start the audio worker: {error}"
                    )));
                    return;
                }
            };

            if let Err(error) = runtime.block_on(run_worker(command_receiver, event_sender.clone()))
            {
                let _ = event_sender.send(PlaybackEvent::Unavailable(error.to_string()));
            }
        })
    {
        error!("Could not start the audio worker thread: {error}");
    }
}

pub fn receive_events(mut playback: ResMut<PlaybackState>, mut saved: ResMut<SavedStations>) {
    let drained = {
        let receiver = playback.events.lock();
        match receiver {
            Ok(mut receiver) => {
                let mut events = Vec::new();
                let mut disconnected = false;
                loop {
                    match receiver.try_recv() {
                        Ok(event) => events.push(event),
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                Ok((events, disconnected))
            }
            Err(error) => {
                drop(error.into_inner());
                Err(())
            }
        }
    };

    let Ok((events, disconnected)) = drained else {
        playback.phase = PlaybackPhase::Failed;
        playback.message = "The audio event channel became unavailable.".to_owned();
        return;
    };

    for event in events {
        match event {
            PlaybackEvent::Connecting {
                station,
                generation,
            } => {
                if generation == playback.generation {
                    playback.station = Some(station.clone());
                    playback.phase = PlaybackPhase::Connecting;
                    playback.message = format!("Connecting to {}…", station.name);
                }
            }
            PlaybackEvent::Started {
                station,
                generation,
            } => {
                if generation == playback.generation {
                    playback.station = Some(station.clone());
                    playback.phase = PlaybackPhase::Playing;
                    playback.message = format!("Now playing · {}", station.name);
                    saved.record_played(&station.uuid);
                }
            }
            PlaybackEvent::Metadata { title, generation } => {
                if generation == playback.generation {
                    playback.metadata = Some(title);
                }
            }
            PlaybackEvent::Ended { generation } => {
                if generation == playback.generation {
                    playback.phase = PlaybackPhase::Idle;
                    playback.message = "The station ended its stream.".to_owned();
                }
            }
            PlaybackEvent::Failed {
                message,
                generation,
            } => {
                if generation == playback.generation {
                    playback.phase = PlaybackPhase::Failed;
                    playback.message = message;
                }
            }
            PlaybackEvent::Unavailable(message) => {
                playback.available = false;
                playback.phase = PlaybackPhase::Failed;
                playback.message = message;
            }
        }
    }
    if disconnected && playback.available {
        playback.available = false;
        playback.phase = PlaybackPhase::Failed;
        playback.message = "The audio worker stopped unexpectedly.".to_owned();
    }
}

async fn run_worker(
    mut commands: UnboundedReceiver<PlaybackCommand>,
    events: UnboundedSender<PlaybackEvent>,
) -> AppResult<()> {
    let output = DeviceSinkBuilder::open_default_sink().map_err(|error| {
        io::Error::other(format!("Could not open an audio output device: {error}"))
    })?;
    let mut player = Arc::new(Player::connect_new(output.mixer()));
    let mut volume = 0.72;
    player.set_volume(volume);
    let client = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;
    let mut cancellation: Option<tokio::sync::watch::Sender<bool>> = None;

    while let Some(command) = commands.recv().await {
        match command {
            PlaybackCommand::Play {
                station,
                generation,
            } => {
                if let Some(cancel) = cancellation.take() {
                    let _ = cancel.send(true);
                }
                player.stop();
                player = Arc::new(Player::connect_new(output.mixer()));
                player.set_volume(volume);
                let _ = events.send(PlaybackEvent::Connecting {
                    station: station.clone(),
                    generation,
                });
                let (cancel_sender, cancel_receiver) = tokio::sync::watch::channel(false);
                cancellation = Some(cancel_sender);
                tokio::spawn(play_station(
                    client.clone(),
                    station,
                    generation,
                    Arc::clone(&player),
                    cancel_receiver,
                    events.clone(),
                ));
            }
            PlaybackCommand::Stop { generation } => {
                if let Some(cancel) = cancellation.take() {
                    let _ = cancel.send(true);
                }
                player.stop();
                player = Arc::new(Player::connect_new(output.mixer()));
                player.set_volume(volume);
                let _ = events.send(PlaybackEvent::Ended { generation });
            }
            PlaybackCommand::Volume(new_volume) => {
                volume = new_volume.clamp(0.0, 1.0);
                player.set_volume(volume);
            }
        }
    }

    if let Some(cancel) = cancellation {
        let _ = cancel.send(true);
    }
    player.stop();
    Ok(())
}

async fn play_station(
    client: Client,
    station: Station,
    generation: u64,
    player: Arc<Player>,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    events: UnboundedSender<PlaybackEvent>,
) {
    let url = if station.url_resolved.is_empty() {
        &station.url
    } else {
        &station.url_resolved
    };
    let url = match Url::parse(url) {
        Ok(url) => url,
        Err(error) => {
            send_failure(&events, generation, format!("Invalid station URL: {error}"));
            return;
        }
    };
    let stream = tokio::select! {
        result = audio::open_stream(&client, url) => match result {
            Ok(stream) => stream,
            Err(error) => {
                send_failure(&events, generation, format!("Could not play {}: {error}", station.name));
                return;
            }
        },
        _ = cancel.changed() => return,
    };
    let crate::audio::StreamPlayback {
        reader,
        mut forwarder,
        mut metadata,
        ..
    } = stream;
    let decoder = tokio::select! {
        result = tokio::task::spawn_blocking(move || {
            Decoder::builder()
                .with_data(reader)
                .with_seekable(false)
                .build()
        }) => match result {
            Ok(Ok(decoder)) => decoder,
            Ok(Err(error)) => {
                forwarder.abort();
                send_failure(&events, generation, format!("Unsupported audio stream: {error}"));
                return;
            }
            Err(error) => {
                forwarder.abort();
                send_failure(&events, generation, format!("Audio decoder stopped unexpectedly: {error}"));
                return;
            }
        },
        _ = cancel.changed() => {
            forwarder.abort();
            return;
        },
    };

    if *cancel.borrow() {
        forwarder.abort();
        return;
    }
    player.append(decoder);
    player.play();
    let _ = events.send(PlaybackEvent::Started {
        station,
        generation,
    });

    tokio::select! {
        result = async {
            loop {
                tokio::select! {
                    metadata = metadata.recv() => {
                        match metadata {
                            Some(title) => {
                                let _ = events.send(PlaybackEvent::Metadata { title, generation });
                            }
                            None => break Ok(()),
                        }
                    }
                    result = &mut forwarder => {
                        break match result {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(error)) => Err(error.to_string()),
                            Err(error) => Err(format!("Audio stream worker failed: {error}")),
                        };
                    }
                }
            }
        } => match result {
            Ok(()) => {
                let _ = events.send(PlaybackEvent::Ended { generation });
            }
            Err(message) => send_failure(&events, generation, message),
        },
        _ = cancel.changed() => {
            forwarder.abort();
        }
    }
}

fn send_failure(events: &UnboundedSender<PlaybackEvent>, generation: u64, message: String) {
    let _ = events.send(PlaybackEvent::Failed {
        message,
        generation,
    });
}
