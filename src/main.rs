mod app;
mod audio;
mod globe;
mod playback;
mod saved;
mod stations;
mod storage;
mod ui;

use std::{env, error::Error, io, time::Duration};

use reqwest::{Client, Url};
use rodio::{Player, decoder::Decoder, stream::DeviceSinkBuilder};

type AppResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const USER_AGENT: &str = "Airglobe/0.1 (cross-platform live-radio desktop app)";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

fn main() -> AppResult<()> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("play") => {
            let url = args.next().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Usage: airglobe play <stream-url>",
                )
            })?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            runtime.block_on(play(Url::parse(&url)?))
        }
        Some("--help" | "-h") => {
            println!(
                "Airglobe — live radio from around the world\n\nUsage:\n  airglobe                 Open the desktop app\n  airglobe play <stream-url>  Play a stream from the command line"
            );
            Ok(())
        }
        None => {
            app::run();
            Ok(())
        }
        Some(command) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Unknown command '{command}'. Try `airglobe --help`."),
        )
        .into()),
    }
}

async fn play(url: Url) -> AppResult<()> {
    let client = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;

    println!("Connecting to {url} ...");
    let mut stream = audio::open_stream(&client, url).await?;
    println!("Playing {}. Press Ctrl+C to stop.", stream.url);

    let decoder = tokio::task::spawn_blocking(move || {
        Decoder::builder()
            .with_data(stream.reader)
            .with_seekable(false)
            .build()
    })
    .await??;

    let output = DeviceSinkBuilder::open_default_sink()?;
    let player = Player::connect_new(output.mixer());
    player.append(decoder);

    tokio::select! {
        signal = tokio::signal::ctrl_c() => {
            signal?;
            player.stop();
            println!("Stopped.");
        }
        result = &mut stream.forwarder => {
            player.stop();
            match result? {
                Ok(()) => eprintln!("The station ended its stream."),
                Err(error) => return Err(error),
            }
        }
    }

    Ok(())
}
