use bevy::prelude::*;
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};

use crate::{globe, playback, saved, stations, ui};

pub fn run() {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.012, 0.025, 0.032)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Airglobe | World Radio".to_owned(),
                resolution: (1440, 900).into(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .add_systems(
            Startup,
            (
                globe::spawn,
                stations::start_service,
                playback::start_service,
                saved::start_service,
            ),
        )
        .add_systems(
            Update,
            (
                globe::rotate,
                stations::receive_events,
                globe::update_selection,
                globe::sync_markers,
                saved::receive_events,
                playback::receive_events,
            )
                .chain(),
        )
        .add_systems(EguiPrimaryContextPass, ui::draw)
        .run();
}
