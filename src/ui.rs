use std::collections::HashMap;

use bevy::ecs::error::Result;
use bevy::prelude::{Local, Res, ResMut};
use bevy_egui::{EguiContexts, egui};

use crate::{
    playback::{PlaybackPhase, PlaybackState},
    saved::SavedStations,
    stations::{DirectoryPhase, DirectoryState, Station, StationCatalog, StationSelection},
};

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(9, 19, 23);
const PANEL: egui::Color32 = egui::Color32::from_rgb(13, 27, 31);
const MUTED: egui::Color32 = egui::Color32::from_rgb(135, 157, 158);
const TEXT: egui::Color32 = egui::Color32::from_rgb(229, 238, 229);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(194, 226, 133);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BrowseMode {
    #[default]
    Nearby,
    Search,
    Favorites,
    Recent,
}

#[derive(Default)]
pub(crate) struct BrowseUiState {
    mode: BrowseMode,
    query: String,
    searched_query: String,
    selected_uuid: Option<String>,
    last_center_uuid: Option<String>,
    catalog_revision: Option<u64>,
    search_revision: Option<u64>,
    station_indices: HashMap<String, usize>,
    search_index: Vec<String>,
    search_results: Vec<usize>,
}

impl BrowseUiState {
    fn update_catalog(&mut self, catalog: &StationCatalog) {
        if self.catalog_revision == Some(catalog.revision) {
            return;
        }

        self.station_indices.clear();
        self.search_index.clear();
        self.station_indices.reserve(catalog.stations.len());
        self.search_index.reserve(catalog.stations.len());
        for (index, station) in catalog.stations.iter().enumerate() {
            self.station_indices.insert(station.uuid.clone(), index);
            self.search_index.push(
                format!(
                    "{} {} {} {}",
                    station.name, station.state, station.country, station.country_code
                )
                .to_lowercase(),
            );
        }
        self.catalog_revision = Some(catalog.revision);
        self.search_revision = None;
    }

    fn update_search_results(&mut self, revision: u64) {
        if self.search_revision == Some(revision) && self.searched_query == self.query {
            return;
        }

        self.search_results.clear();
        let terms = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        if !terms.is_empty() {
            self.search_results = self
                .search_index
                .iter()
                .enumerate()
                .filter(|(_, fields)| terms.iter().all(|term| fields.contains(term)))
                .take(100)
                .map(|(index, _)| index)
                .collect();
        }
        self.searched_query.clone_from(&self.query);
        self.search_revision = Some(revision);
    }

    fn visible_station_indices(
        &self,
        selection: &StationSelection,
        saved: &SavedStations,
    ) -> Vec<usize> {
        let ids = match self.mode {
            BrowseMode::Nearby => {
                return selection
                    .stations
                    .iter()
                    .filter_map(|station| self.station_indices.get(&station.uuid).copied())
                    .collect();
            }
            BrowseMode::Search => return self.search_results.clone(),
            BrowseMode::Favorites => &saved.favorites,
            BrowseMode::Recent => &saved.recent,
        };
        ids.iter()
            .filter_map(|uuid| self.station_indices.get(uuid).copied())
            .collect()
    }
}

pub(crate) fn draw(
    mut contexts: EguiContexts,
    mut browse: Local<BrowseUiState>,
    directory: Res<DirectoryState>,
    catalog: Res<StationCatalog>,
    mut selection: ResMut<StationSelection>,
    mut playback: ResMut<PlaybackState>,
    mut saved: ResMut<SavedStations>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = egui::Color32::from_rgb(7, 15, 18);
    visuals.selection.bg_fill = ACCENT;
    ctx.set_visuals(visuals);

    browse.update_catalog(&catalog);
    browse.update_search_results(catalog.revision);
    if browse.mode == BrowseMode::Nearby && browse.last_center_uuid != selection.center_uuid {
        browse.selected_uuid = selection.selected_uuid.clone();
        browse.last_center_uuid.clone_from(&selection.center_uuid);
    }
    if browse.selected_uuid.is_none() {
        browse.selected_uuid = selection.selected_uuid.clone();
    }

    let screen_rect = ctx.content_rect();
    let player_detail = match playback.phase {
        PlaybackPhase::Playing => playback
            .metadata
            .clone()
            .or_else(|| {
                playback
                    .station
                    .as_ref()
                    .map(|station| station.name.clone())
            })
            .unwrap_or_else(|| playback.message.clone()),
        PlaybackPhase::Idle | PlaybackPhase::Connecting | PlaybackPhase::Failed => {
            playback.message.clone()
        }
    };
    let directory_label = match directory.phase {
        DirectoryPhase::Starting => "OPENING LOCAL CACHE".to_owned(),
        DirectoryPhase::Refreshing => {
            format!("SYNCING · {} STATIONS", directory.station_count)
        }
        DirectoryPhase::Ready => format!("{} STATIONS CACHED", directory.station_count),
        DirectoryPhase::Offline => format!("OFFLINE · {} CACHED", directory.station_count),
    };
    egui::Area::new(egui::Id::new("airglobe_shell"))
        .fixed_pos(screen_rect.min)
        .default_size(screen_rect.size())
        .movable(false)
        .show(ctx, |ui| {
            ui.set_min_size(screen_rect.size());
            ui.set_max_size(screen_rect.size());

            egui::Panel::top("airglobe_header")
                .default_size(68.0)
                .frame(egui::Frame::new().fill(PANEL))
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(18.0);
                        ui.label(
                            egui::RichText::new("◉  AIRGLOBE")
                                .size(19.0)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.add_space(18.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.label(
                            egui::RichText::new("WORLD RADIO")
                                .size(11.0)
                                .strong()
                                .color(MUTED),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(22.0);
                            ui.label(
                                egui::RichText::new(format!("●  {directory_label}"))
                                    .size(10.0)
                                    .color(MUTED),
                            );
                        });
                    });
                });

            egui::Panel::bottom("airglobe_player")
                .default_size(92.0)
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(34, 53, 56))),
                )
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(22.0);
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(match playback.phase {
                                    PlaybackPhase::Idle => "AIRGLOBE PLAYER",
                                    PlaybackPhase::Connecting => "CONNECTING",
                                    PlaybackPhase::Playing => "NOW PLAYING",
                                    PlaybackPhase::Failed => "PLAYBACK ERROR",
                                })
                                .size(10.0)
                                .strong()
                                .color(ACCENT),
                            );
                            ui.label(egui::RichText::new(&player_detail).size(14.0).color(TEXT));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(20.0);
                            let mut volume = playback.volume;
                            if ui
                                .add_enabled(
                                    playback.available,
                                    egui::Slider::new(&mut volume, 0.0..=1.0)
                                        .show_value(false)
                                        .text("VOLUME"),
                                )
                                .changed()
                            {
                                playback.set_volume(volume);
                            }
                            ui.add_space(12.0);
                            let can_stop =
                                playback.available && playback.phase != PlaybackPhase::Idle;
                            if ui
                                .add_enabled(can_stop, egui::Button::new("■  STOP"))
                                .clicked()
                            {
                                playback.stop();
                            }
                            ui.add_space(8.0);
                            let selected_station = browse
                                .selected_uuid
                                .as_ref()
                                .and_then(|uuid| browse.station_indices.get(uuid))
                                .and_then(|index| catalog.stations.get(*index))
                                .cloned();
                            let can_play = playback.available && selected_station.is_some();
                            if ui
                                .add_enabled(can_play, egui::Button::new("▶  PLAY"))
                                .clicked()
                                && let Some(station) = selected_station
                            {
                                playback.play(station);
                            }
                        });
                    });
                });

            egui::Panel::right("airglobe_directory")
                .resizable(false)
                .default_size(338.0)
                .frame(
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(34, 53, 56))),
                )
                .show(ui, |ui| {
                    ui.add_space(24.0);
                    ui.label(
                        egui::RichText::new("WORLD RADIO DIRECTORY")
                            .size(10.0)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.heading(egui::RichText::new("Find your signal").color(TEXT));
                    ui.label(
                        egui::RichText::new(format!(
                            "{} mapped stations · {}",
                            directory.station_count, directory.message
                        ))
                        .size(11.0)
                        .color(MUTED),
                    );
                    ui.add_space(12.0);

                    let nearby_count = selection.stations.len();
                    let favorites_count = saved.favorites.len();
                    let recent_count = saved.recent.len();
                    ui.horizontal_wrapped(|ui| {
                        for (mode, label, count) in [
                            (BrowseMode::Nearby, "NEARBY", nearby_count),
                            (BrowseMode::Search, "SEARCH", browse.search_results.len()),
                            (BrowseMode::Favorites, "SAVED", favorites_count),
                            (BrowseMode::Recent, "RECENT", recent_count),
                        ] {
                            if ui
                                .selectable_label(browse.mode == mode, format!("{label}  {count}"))
                                .clicked()
                            {
                                browse.mode = mode;
                                if mode == BrowseMode::Nearby {
                                    browse.selected_uuid = selection.selected_uuid.clone();
                                    browse.last_center_uuid.clone_from(&selection.center_uuid);
                                }
                            }
                        }
                    });
                    if browse.mode == BrowseMode::Search {
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut browse.query)
                                .hint_text("Station, city/state, or country")
                                .desired_width(f32::INFINITY),
                        );
                        if response.changed() {
                            browse.update_search_results(catalog.revision);
                        }
                    }
                    if browse.mode == BrowseMode::Nearby {
                        let center_station = selection.stations.iter().find(|station| {
                            Some(station.uuid.as_str()) == selection.center_uuid.as_deref()
                        });
                        if let Some(station) = center_station {
                            let location = [station.state.as_str(), station.country.as_str()]
                                .into_iter()
                                .filter(|part| !part.is_empty())
                                .collect::<Vec<_>>()
                                .join(" · ");
                            ui.label(
                                egui::RichText::new(location)
                                    .size(12.0)
                                    .strong()
                                    .color(TEXT),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new("Rotate the globe to find nearby signals.")
                                    .size(12.0)
                                    .color(MUTED),
                            );
                        }
                    }

                    let station_indices = browse.visible_station_indices(&selection, &saved);
                    let mut selected_uuid = None;
                    let mut station_to_play: Option<Station> = None;
                    let mut favorite_to_toggle = None;
                    egui::ScrollArea::vertical()
                        .id_salt("station-browser-list")
                        .max_height((screen_rect.height() - 370.0).max(100.0))
                        .show(ui, |ui| {
                            for index in &station_indices {
                                let Some(station) = catalog.stations.get(*index) else {
                                    continue;
                                };
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        let is_selected = browse.selected_uuid.as_deref()
                                            == Some(station.uuid.as_str());
                                        if ui
                                            .selectable_label(
                                                is_selected,
                                                egui::RichText::new(&station.name)
                                                    .size(12.0)
                                                    .color(TEXT),
                                            )
                                            .clicked()
                                        {
                                            selected_uuid = Some(station.uuid.clone());
                                        }
                                        let location =
                                            [station.state.as_str(), station.country.as_str()]
                                                .into_iter()
                                                .filter(|part| !part.is_empty())
                                                .collect::<Vec<_>>()
                                                .join(" · ");
                                        if !location.is_empty() {
                                            ui.label(
                                                egui::RichText::new(location)
                                                    .size(10.0)
                                                    .color(MUTED),
                                            );
                                        }
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    playback.available,
                                                    egui::Button::new("▶"),
                                                )
                                                .on_hover_text("Play this station")
                                                .clicked()
                                            {
                                                selected_uuid = Some(station.uuid.clone());
                                                station_to_play = Some(station.clone());
                                            }
                                            let is_favorite = saved.is_favorite(&station.uuid);
                                            if ui
                                                .add_enabled(
                                                    saved.available,
                                                    egui::Button::new(if is_favorite {
                                                        "★"
                                                    } else {
                                                        "☆"
                                                    }),
                                                )
                                                .on_hover_text(if is_favorite {
                                                    "Remove favorite"
                                                } else {
                                                    "Add favorite"
                                                })
                                                .clicked()
                                            {
                                                favorite_to_toggle = Some(station.uuid.clone());
                                            }
                                        },
                                    );
                                });
                            }
                        });
                    if let Some(uuid) = selected_uuid {
                        browse.selected_uuid = Some(uuid.clone());
                        if browse.mode == BrowseMode::Nearby {
                            selection.selected_uuid = Some(uuid);
                        }
                    }
                    if let Some(station) = station_to_play {
                        browse.selected_uuid = Some(station.uuid.clone());
                        playback.play(station);
                    }
                    if let Some(uuid) = favorite_to_toggle {
                        saved.toggle_favorite(&uuid);
                    }
                    if station_indices.is_empty() {
                        let empty_message = match browse.mode {
                            BrowseMode::Nearby => "No station is visible under the reticle.",
                            BrowseMode::Search if browse.query.trim().is_empty() => {
                                "Enter a station, city/state, or country to search."
                            }
                            BrowseMode::Search => "No stations match that search.",
                            BrowseMode::Favorites => "No favorites saved yet.",
                            BrowseMode::Recent => "Stations you play will appear here.",
                        };
                        ui.label(egui::RichText::new(empty_message).size(11.0).color(MUTED));
                    }
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(&saved.message).size(10.0).color(MUTED));
                });

            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
                .show(ui, |ui| {
                    let map_rect = ui.max_rect();
                    let painter = ui.painter();
                    painter.text(
                        map_rect.left_top() + egui::vec2(20.0, 16.0),
                        egui::Align2::LEFT_TOP,
                        "DRAG TO ROTATE  ·  SCROLL TO ZOOM",
                        egui::FontId::proportional(10.0),
                        MUTED,
                    );
                });
        });

    egui::Area::new(egui::Id::new("airglobe_reticle"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen_rect.center() - egui::vec2(32.0, 32.0))
        .interactable(false)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::hover());
            let center = rect.center();
            let painter = ui.painter();
            let ring = egui::Stroke::new(
                1.0,
                egui::Color32::from_rgba_unmultiplied(194, 226, 133, 170),
            );
            painter.circle_stroke(center, 13.0, ring);
            painter.circle_filled(center, 2.0, ACCENT);
            for (start, end) in [
                (egui::vec2(-21.0, 0.0), egui::vec2(-7.0, 0.0)),
                (egui::vec2(7.0, 0.0), egui::vec2(21.0, 0.0)),
                (egui::vec2(0.0, -21.0), egui::vec2(0.0, -7.0)),
                (egui::vec2(0.0, 7.0), egui::vec2(0.0, 21.0)),
            ] {
                painter.line_segment([center + start, center + end], ring);
            }
            painter.text(
                center + egui::vec2(0.0, 24.0),
                egui::Align2::CENTER_TOP,
                "CENTER RETICLE",
                egui::FontId::proportional(9.0),
                MUTED,
            );
        });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::BrowseUiState;
    use crate::stations::{Station, StationCatalog};

    fn station(uuid: &str, name: &str, state: &str, country: &str) -> Station {
        Station {
            uuid: uuid.to_owned(),
            name: name.to_owned(),
            url: "https://radio.example/live".to_owned(),
            url_resolved: String::new(),
            country: country.to_owned(),
            country_code: String::new(),
            state: state.to_owned(),
            language: String::new(),
            latitude: 0.0,
            longitude: 0.0,
            last_check_ok: Some(1),
        }
    }

    #[test]
    fn search_matches_station_name_city_and_country() {
        let mut catalog = StationCatalog {
            stations: vec![
                station("vienna", "Evening Radio", "Vienna", "Austria"),
                station("tokyo", "Tokyo Jazz", "Tokyo", "Japan"),
            ],
            revision: 1,
        };
        let mut browse = BrowseUiState::default();
        browse.update_catalog(&catalog);

        browse.query = "vienna austria".to_owned();
        browse.update_search_results(catalog.revision);
        assert_eq!(browse.search_results, vec![0]);

        browse.query = "tokyo jazz".to_owned();
        browse.update_search_results(catalog.revision);
        assert_eq!(browse.search_results, vec![1]);

        catalog.revision += 1;
        catalog.stations[1].name = "Tokyo Classical".to_owned();
        browse.query = "tokyo classical".to_owned();
        browse.update_catalog(&catalog);
        browse.update_search_results(catalog.revision);
        assert_eq!(browse.search_results, vec![1]);
    }
}
