use std::{sync::Mutex, thread};

use bevy::prelude::*;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::storage::StationStore;

#[derive(Resource)]
pub struct SavedStations {
    pub favorites: Vec<String>,
    pub recent: Vec<String>,
    pub message: String,
    pub available: bool,
    commands: UnboundedSender<SavedCommand>,
    events: Mutex<UnboundedReceiver<SavedEvent>>,
}

enum SavedCommand {
    ToggleFavorite(String),
    RecordPlayed(String),
}

enum SavedEvent {
    Snapshot {
        favorites: Vec<String>,
        recent: Vec<String>,
    },
    Failed(String),
}

pub fn start_service(mut commands: Commands) {
    let (command_sender, command_receiver) = mpsc::unbounded_channel();
    let (event_sender, event_receiver) = mpsc::unbounded_channel();
    commands.insert_resource(SavedStations {
        favorites: Vec::new(),
        recent: Vec::new(),
        message: "Loading favorites and listening history…".to_owned(),
        available: true,
        commands: command_sender,
        events: Mutex::new(event_receiver),
    });

    if let Err(error) = thread::Builder::new()
        .name("airglobe-saved-stations".to_owned())
        .spawn(move || {
            if let Err(error) = run_worker(command_receiver, event_sender.clone()) {
                let _ = event_sender.send(SavedEvent::Failed(format!(
                    "Could not access saved stations: {error}"
                )));
            }
        })
    {
        bevy::log::error!("Could not start saved station worker: {error}");
    }
}

pub fn receive_events(mut saved: ResMut<SavedStations>) {
    let drained = {
        let receiver = saved.events.lock();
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
        saved.available = false;
        saved.message = "Saved station events became unavailable.".to_owned();
        return;
    };

    let mut received_failure = false;
    for event in events {
        match event {
            SavedEvent::Snapshot { favorites, recent } => {
                saved.favorites = favorites;
                saved.recent = recent;
                saved.message = "Favorites and history are saved on this device.".to_owned();
            }
            SavedEvent::Failed(message) => {
                received_failure = true;
                saved.message = message;
            }
        }
    }

    if disconnected {
        saved.available = false;
        if !received_failure {
            saved.message = "The saved station service stopped unexpectedly.".to_owned();
        }
    }
}

impl SavedStations {
    pub fn is_favorite(&self, station_uuid: &str) -> bool {
        self.favorites.iter().any(|uuid| uuid == station_uuid)
    }

    pub fn toggle_favorite(&mut self, station_uuid: &str) {
        if self
            .commands
            .send(SavedCommand::ToggleFavorite(station_uuid.to_owned()))
            .is_err()
        {
            self.available = false;
            self.message = "The saved station service is unavailable.".to_owned();
        }
    }

    pub fn record_played(&mut self, station_uuid: &str) {
        if self
            .commands
            .send(SavedCommand::RecordPlayed(station_uuid.to_owned()))
            .is_err()
        {
            self.available = false;
            self.message = "The saved station service is unavailable.".to_owned();
        }
    }
}

fn run_worker(
    mut commands: UnboundedReceiver<SavedCommand>,
    events: UnboundedSender<SavedEvent>,
) -> crate::AppResult<()> {
    let mut store = StationStore::open()?;
    send_snapshot(&store, &events)?;

    while let Some(command) = commands.blocking_recv() {
        let result = match command {
            SavedCommand::ToggleFavorite(uuid) => store.toggle_favorite(&uuid),
            SavedCommand::RecordPlayed(uuid) => store.record_played(&uuid),
        };
        match result {
            Ok(()) => send_snapshot(&store, &events)?,
            Err(error) => {
                let _ = events.send(SavedEvent::Failed(error.to_string()));
            }
        }
    }
    Ok(())
}

fn send_snapshot(
    store: &StationStore,
    events: &UnboundedSender<SavedEvent>,
) -> crate::AppResult<()> {
    let (favorites, recent) = store.load_saved_ids()?;
    events
        .send(SavedEvent::Snapshot { favorites, recent })
        .map_err(|_| std::io::Error::other("Saved station UI stopped receiving updates."))?;
    Ok(())
}
