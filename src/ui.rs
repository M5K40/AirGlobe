use bevy::ecs::error::Result;
use bevy::prelude::{Local, Res};
use bevy_egui::{EguiContexts, egui};

use crate::stations::{DirectoryPhase, DirectoryState};

const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(9, 19, 23);
const PANEL: egui::Color32 = egui::Color32::from_rgb(13, 27, 31);
const MUTED: egui::Color32 = egui::Color32::from_rgb(135, 157, 158);
const TEXT: egui::Color32 = egui::Color32::from_rgb(229, 238, 229);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(194, 226, 133);

pub fn draw(
    mut contexts: EguiContexts,
    mut volume: Local<f32>,
    directory: Res<DirectoryState>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = egui::Color32::from_rgb(7, 15, 18);
    visuals.selection.bg_fill = ACCENT;
    ctx.set_visuals(visuals);

    let screen_rect = ctx.content_rect();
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
                .default_size(86.0)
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
                                egui::RichText::new("NOTHING TUNED IN")
                                    .size(10.0)
                                    .strong()
                                    .color(ACCENT),
                            );
                            ui.label(
                                egui::RichText::new("Choose a station to start listening")
                                    .size(14.0)
                                    .color(TEXT),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(20.0);
                            ui.add_enabled(
                                false,
                                egui::Slider::new(&mut *volume, 0.0..=1.0)
                                    .show_value(false)
                                    .text("VOLUME"),
                            );
                            ui.add_space(12.0);
                            ui.add_enabled(false, egui::Button::new("▶"));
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
                    ui.add_space(28.0);
                    ui.label(
                        egui::RichText::new("YOUR LISTENING ROOM")
                            .size(10.0)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.add_space(8.0);
                    ui.heading(egui::RichText::new("Explore the airwaves").color(TEXT));
                    ui.add_space(7.0);
                    ui.label(
                        egui::RichText::new(
                            "Find a signal anywhere on Earth and let the world come to you.",
                        )
                        .size(13.0)
                        .color(MUTED),
                    );
                    ui.add_space(24.0);
                    ui.separator();
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("LOCAL STATION CACHE")
                                .size(10.0)
                                .strong()
                                .color(MUTED),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(directory.station_count.to_string())
                                    .size(10.0)
                                    .color(ACCENT),
                            );
                        });
                    });
                    ui.add_space(14.0);
                    egui::Frame::new()
                        .fill(BACKGROUND)
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(34, 53, 56)))
                        .inner_margin(16.0)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} mapped stations",
                                    directory.station_count
                                ))
                                .size(13.0)
                                .color(TEXT),
                            );
                            ui.add_space(5.0);
                            ui.label(
                                egui::RichText::new(&directory.message)
                                    .size(11.0)
                                    .color(MUTED),
                            );
                        });
                });

            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT))
                .show(ui, |ui| {
                    let center = ui.max_rect().center();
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
        });

    Ok(())
}
