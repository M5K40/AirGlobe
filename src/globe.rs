use std::collections::BTreeMap;

use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit},
    prelude::*,
};

use crate::stations::{Station, StationCatalog, StationSelection};

const GLOBE_RADIUS: f32 = 2.55;
const MARKER_SURFACE_RADIUS: f32 = GLOBE_RADIUS + 0.035;
const GLOBE_DRAG_SENSITIVITY: f32 = 0.0045;
const MAX_GLOBE_PITCH: f32 = std::f32::consts::FRAC_PI_2 - 0.02;

#[derive(Component)]
pub struct Globe;

#[derive(Component)]
pub(crate) struct StationMarker;

#[derive(Resource)]
pub(crate) struct GlobeAssets {
    root: Entity,
    marker_mesh: Handle<Mesh>,
    marker_material: Handle<StandardMaterial>,
    selected_marker_material: Handle<StandardMaterial>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StationCluster {
    position: Vec3,
    count: usize,
}

#[derive(Default)]
struct ClusterAccumulator {
    position_sum: Vec3,
    count: usize,
}

#[derive(Default)]
pub(crate) struct StationDirectionCache {
    revision: Option<u64>,
    directions: Vec<Vec3>,
}

#[derive(Default)]
pub(crate) struct GlobeDragState {
    yaw: f32,
    pitch: f32,
    dragging: bool,
}

pub fn spawn(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 0.0, 7.5).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    let earth_texture = images.add(make_earth_texture());
    let globe_root = commands
        .spawn((Transform::from_rotation(initial_globe_rotation()), Globe))
        .id();

    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(GLOBE_RADIUS).mesh().uv(128, 80))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(earth_texture),
            metallic: 0.08,
            perceptual_roughness: 0.82,
            ..default()
        })),
        ChildOf(globe_root),
    ));

    let marker_mesh = meshes.add(Sphere::new(1.0).mesh().uv(24, 16));
    let marker_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.35, 1.0, 0.04),
        emissive: LinearRgba::new(0.03, 0.75, 0.01, 1.0),
        perceptual_roughness: 0.32,
        metallic: 0.04,
        ..default()
    });
    let selected_marker_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.7, 1.0, 0.22),
        emissive: LinearRgba::new(0.12, 1.0, 0.03, 1.0),
        perceptual_roughness: 0.28,
        metallic: 0.04,
        ..default()
    });

    commands.spawn((
        PointLight {
            intensity: 1_800_000.0,
            range: 24.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-3.5, 4.0, 5.5),
    ));

    commands.spawn((
        DirectionalLight {
            illuminance: 1_200.0,
            ..default()
        },
        Transform::from_xyz(4.0, 2.0, -3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.insert_resource(GlobeAssets {
        root: globe_root,
        marker_mesh,
        marker_material,
        selected_marker_material,
    });
}

pub fn rotate(
    buttons: Res<ButtonInput<MouseButton>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    mouse_scroll: Res<AccumulatedMouseScroll>,
    windows: Query<&Window>,
    mut camera: Query<&mut Transform, (With<Camera3d>, Without<Globe>)>,
    mut drag: Local<GlobeDragState>,
) {
    let window = windows.single().ok();
    let cursor = window.and_then(Window::cursor_position);
    let cursor_over_globe = window.zip(cursor).is_some_and(|(window, cursor)| {
        cursor.x >= 0.0
            && cursor.x < window.width() - 338.0
            && cursor.y > 68.0
            && cursor.y < window.height() - 92.0
    });

    if let Ok(mut transform) = camera.single_mut() {
        if buttons.just_pressed(MouseButton::Left) && cursor_over_globe {
            drag.dragging = true;
        }

        if drag.dragging
            && (buttons.pressed(MouseButton::Left) || buttons.just_released(MouseButton::Left))
        {
            let delta = mouse_motion.delta * GLOBE_DRAG_SENSITIVITY;
            if delta.length_squared() > 0.0 {
                let yaw_delta = -delta.x;
                let requested_pitch = drag.pitch + delta.y;
                let pitch = requested_pitch.clamp(-MAX_GLOBE_PITCH, MAX_GLOBE_PITCH);
                drag.yaw = (drag.yaw + yaw_delta).rem_euclid(std::f32::consts::TAU);
                drag.pitch = pitch;
                orbit_camera(&mut transform, drag.yaw, drag.pitch);
            }
            if buttons.just_released(MouseButton::Left) {
                drag.dragging = false;
            }
        } else {
            drag.dragging = false;
        }
        if cursor_over_globe && mouse_scroll.delta.y != 0.0 {
            let scroll_scale = match mouse_scroll.unit {
                MouseScrollUnit::Line => 0.28,
                MouseScrollUnit::Pixel => 0.0025,
            };
            let distance = transform.translation.length();
            if distance > 0.0 {
                let zoomed_distance =
                    (distance - mouse_scroll.delta.y * scroll_scale).clamp(3.5, 10.0);
                transform.translation = transform.translation.normalize() * zoomed_distance;
            }
        }
    }
}

pub fn sync_markers(
    mut commands: Commands,
    catalog: Res<StationCatalog>,
    selection: Res<StationSelection>,
    assets: Res<GlobeAssets>,
    camera: Query<&Transform, With<Camera3d>>,
    existing_markers: Query<Entity, With<StationMarker>>,
    mut last_layout: Local<Option<(u64, u8, Option<String>)>>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };

    let zoom_level = zoom_cluster_level(camera.translation.length());
    let layout = (catalog.revision, zoom_level, selection.center_uuid.clone());
    if last_layout.as_ref() == Some(&layout) {
        return;
    }
    *last_layout = Some(layout);

    for marker in &existing_markers {
        commands.entity(marker).despawn();
    }

    let cell_degrees = 2.0 * 1.55_f64.powi(i32::from(zoom_level));
    let clusters = cluster_stations(&catalog.stations, cell_degrees);
    let selected_direction = selection
        .stations
        .iter()
        .find(|station| Some(station.uuid.as_str()) == selection.center_uuid.as_deref())
        .map(|station| project_coordinates(station.latitude, station.longitude, 1.0));
    let selected_cluster = selected_direction.and_then(|direction| {
        clusters
            .iter()
            .enumerate()
            .max_by(|left, right| {
                left.1
                    .position
                    .dot(direction)
                    .total_cmp(&right.1.position.dot(direction))
            })
            .map(|(index, _)| index)
    });
    for (index, cluster) in clusters.into_iter().enumerate() {
        let marker_scale = 0.013 + (cluster.count as f32).ln_1p() * 0.002;
        let selected = Some(index) == selected_cluster;
        commands.spawn((
            Mesh3d(assets.marker_mesh.clone()),
            MeshMaterial3d(if selected {
                assets.selected_marker_material.clone()
            } else {
                assets.marker_material.clone()
            }),
            Transform {
                translation: cluster.position * MARKER_SURFACE_RADIUS,
                scale: Vec3::splat(if selected {
                    marker_scale * 1.35
                } else {
                    marker_scale
                }),
                ..default()
            },
            StationMarker,
            ChildOf(assets.root),
        ));
    }
}

pub(crate) fn update_selection(
    catalog: Res<StationCatalog>,
    globe: Query<&Transform, With<Globe>>,
    camera: Query<&Transform, With<Camera3d>>,
    mut selection: ResMut<StationSelection>,
    mut direction_cache: Local<StationDirectionCache>,
    mut last_catalog_revision: Local<Option<u64>>,
) {
    let Ok(globe) = globe.single() else {
        return;
    };
    let Ok(camera) = camera.single() else {
        return;
    };

    if direction_cache.revision != Some(catalog.revision)
        || direction_cache.directions.len() != catalog.stations.len()
    {
        direction_cache.directions = catalog
            .stations
            .iter()
            .map(|station| {
                if valid_coordinates(station) {
                    project_coordinates(station.latitude, station.longitude, 1.0)
                } else {
                    Vec3::ZERO
                }
            })
            .collect();
        direction_cache.revision = Some(catalog.revision);
    }

    let local_forward = camera_facing_globe_direction(globe.rotation, camera.forward().as_vec3());
    let nearest = nearest_visible_station(
        &catalog.stations,
        &direction_cache.directions,
        local_forward,
    );

    let Some((nearest, nearest_direction, _)) = nearest else {
        if selection.center_uuid.take().is_some() || !selection.stations.is_empty() {
            selection.selected_uuid = None;
            selection.stations.clear();
            selection.revision = selection.revision.wrapping_add(1);
        }
        *last_catalog_revision = Some(catalog.revision);
        return;
    };

    let catalog_changed = *last_catalog_revision != Some(catalog.revision);
    if selection.center_uuid.as_deref() == Some(&nearest.uuid) && !catalog_changed {
        return;
    }

    let neighborhood_threshold = 0.3_f64.to_radians().cos() as f32;
    let same_country = !nearest.country_code.is_empty();
    let mut nearby = catalog
        .stations
        .iter()
        .zip(&direction_cache.directions)
        .filter(|(station, direction)| {
            valid_coordinates(station)
                && direction.length_squared() > 0.0
                && (!same_country
                    || station
                        .country_code
                        .eq_ignore_ascii_case(&nearest.country_code))
                && nearest_direction.dot(**direction) >= neighborhood_threshold
        })
        .map(|(station, _)| station.clone())
        .collect::<Vec<_>>();
    nearby.sort_by_cached_key(|station| station.name.to_lowercase());

    selection.center_uuid = Some(nearest.uuid.clone());
    if !nearby
        .iter()
        .any(|station| Some(station.uuid.as_str()) == selection.selected_uuid.as_deref())
    {
        selection.selected_uuid = nearby.first().map(|station| station.uuid.clone());
    }
    selection.stations = nearby;
    selection.revision = selection.revision.wrapping_add(1);
    *last_catalog_revision = Some(catalog.revision);
}

fn valid_coordinates(station: &Station) -> bool {
    station.latitude.is_finite()
        && station.longitude.is_finite()
        && (-90.0..=90.0).contains(&station.latitude)
        && (-180.0..=180.0).contains(&station.longitude)
}

fn nearest_visible_station<'a>(
    stations: &'a [Station],
    directions: &[Vec3],
    forward: Vec3,
) -> Option<(&'a Station, Vec3, f32)> {
    stations
        .iter()
        .zip(directions)
        .filter(|(station, direction)| {
            valid_coordinates(station) && direction.length_squared() > 0.0
        })
        .filter_map(|(station, direction)| {
            let alignment = forward.dot(*direction);
            (alignment > 0.0).then_some((station, *direction, alignment))
        })
        .max_by(|left, right| left.2.total_cmp(&right.2))
}

fn camera_facing_globe_direction(globe_rotation: Quat, camera_forward: Vec3) -> Vec3 {
    globe_rotation.inverse() * -camera_forward
}

fn initial_globe_rotation() -> Quat {
    Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)
        * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
}

fn orbit_camera(camera: &mut Transform, yaw: f32, pitch: f32) {
    let distance = camera.translation.length();
    let cos_pitch = pitch.cos();
    camera.translation = Vec3::new(
        distance * cos_pitch * yaw.sin(),
        distance * pitch.sin(),
        distance * cos_pitch * yaw.cos(),
    );
    camera.look_at(Vec3::ZERO, Vec3::Y);
}

fn zoom_cluster_level(camera_distance: f32) -> u8 {
    ((camera_distance - 3.5) / 1.5).round().clamp(0.0, 5.0) as u8
}

fn cluster_stations(stations: &[Station], cell_degrees: f64) -> Vec<StationCluster> {
    let cell_degrees = cell_degrees.clamp(0.5, 30.0);
    let longitude_cells = (360.0 / cell_degrees).ceil() as i32;
    let mut clusters = BTreeMap::<(i32, i32), ClusterAccumulator>::new();

    for station in stations {
        if !station.latitude.is_finite()
            || !station.longitude.is_finite()
            || !(-90.0..=90.0).contains(&station.latitude)
            || !(-180.0..=180.0).contains(&station.longitude)
        {
            continue;
        }

        let latitude_cell = ((station.latitude + 90.0) / cell_degrees).floor() as i32;
        let longitude_cell = (((station.longitude + 180.0) / cell_degrees).floor() as i32)
            .rem_euclid(longitude_cells);
        let longitude_cell = if longitude_cell == longitude_cells - 1
            || station.latitude.abs() > 90.0 - cell_degrees * 0.5
        {
            0
        } else {
            longitude_cell
        };
        let cluster = clusters.entry((latitude_cell, longitude_cell)).or_default();
        cluster.position_sum += project_coordinates(station.latitude, station.longitude, 1.0);
        cluster.count += 1;
    }

    clusters
        .into_values()
        .filter_map(|cluster| {
            (cluster.count > 0 && cluster.position_sum.length_squared() > f32::EPSILON).then(|| {
                StationCluster {
                    position: cluster.position_sum.normalize(),
                    count: cluster.count,
                }
            })
        })
        .collect()
}

fn project_coordinates(latitude: f64, longitude: f64, radius: f32) -> Vec3 {
    let latitude = latitude.to_radians() as f32;
    let longitude = (longitude + 180.0).to_radians() as f32;
    let cos_latitude = latitude.cos();

    Vec3::new(
        radius * cos_latitude * longitude.cos(),
        radius * cos_latitude * longitude.sin(),
        radius * latitude.sin(),
    )
}

fn make_earth_texture() -> Image {
    Image::from_buffer(
        include_bytes!("../assets/earth_country_map.png"),
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::linear(),
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .expect("bundled country map texture must be a valid PNG")
}

#[cfg(test)]
fn is_land(longitude: f64, latitude: f64) -> bool {
    LAND_POLYGONS
        .iter()
        .any(|polygon| point_in_polygon(longitude, latitude, polygon))
}

#[cfg(test)]
fn point_in_polygon(longitude: f64, latitude: f64, polygon: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let mut previous = polygon.len() - 1;

    for current in 0..polygon.len() {
        let (current_lon, current_lat) = polygon[current];
        let (previous_lon, previous_lat) = polygon[previous];
        let crosses_latitude = (current_lat > latitude) != (previous_lat > latitude);
        if crosses_latitude {
            let crossing_lon = (previous_lon - current_lon) * (latitude - current_lat)
                / (previous_lat - current_lat)
                + current_lon;
            if longitude < crossing_lon {
                inside = !inside;
            }
        }
        previous = current;
    }

    inside
}

#[cfg(test)]
const LAND_POLYGONS: &[&[(f64, f64)]] = &[
    &[
        (-168.0, 66.0),
        (-151.0, 70.0),
        (-137.0, 60.0),
        (-130.0, 53.0),
        (-124.0, 49.0),
        (-123.0, 42.0),
        (-117.0, 32.0),
        (-108.0, 29.0),
        (-105.0, 22.0),
        (-98.0, 17.0),
        (-90.0, 19.0),
        (-84.0, 25.0),
        (-80.0, 32.0),
        (-75.0, 36.0),
        (-67.0, 45.0),
        (-60.0, 52.0),
        (-79.0, 58.0),
        (-95.0, 68.0),
        (-112.0, 72.0),
        (-130.0, 70.0),
        (-150.0, 72.0),
    ],
    &[
        (-81.0, 12.0),
        (-74.0, 9.0),
        (-65.0, 4.0),
        (-51.0, 2.0),
        (-35.0, -8.0),
        (-40.0, -22.0),
        (-48.0, -29.0),
        (-53.0, -40.0),
        (-68.0, -56.0),
        (-75.0, -48.0),
        (-72.0, -34.0),
        (-78.0, -18.0),
    ],
    &[
        (-11.0, 36.0),
        (-6.0, 44.0),
        (3.0, 51.0),
        (8.0, 56.0),
        (18.0, 60.0),
        (28.0, 70.0),
        (45.0, 68.0),
        (58.0, 73.0),
        (80.0, 74.0),
        (104.0, 70.0),
        (128.0, 66.0),
        (150.0, 60.0),
        (168.0, 57.0),
        (178.0, 51.0),
        (160.0, 48.0),
        (145.0, 43.0),
        (135.0, 35.0),
        (122.0, 31.0),
        (118.0, 23.0),
        (108.0, 21.0),
        (106.0, 10.0),
        (98.0, 8.0),
        (92.0, 22.0),
        (82.0, 8.0),
        (74.0, 8.0),
        (69.0, 24.0),
        (60.0, 25.0),
        (51.0, 29.0),
        (43.0, 13.0),
        (35.0, 31.0),
        (27.0, 36.0),
        (20.0, 40.0),
        (12.0, 45.0),
        (2.0, 43.0),
        (-5.0, 36.0),
    ],
    &[
        (-17.0, 37.0),
        (-5.0, 35.0),
        (10.0, 37.0),
        (24.0, 32.0),
        (34.0, 30.0),
        (43.0, 12.0),
        (50.0, 1.0),
        (43.0, -12.0),
        (40.0, -22.0),
        (31.0, -34.0),
        (19.0, -35.0),
        (12.0, -18.0),
        (4.0, -12.0),
        (-2.0, -5.0),
        (-8.0, 5.0),
        (-15.0, 12.0),
    ],
    &[
        (112.0, -11.0),
        (130.0, -11.0),
        (145.0, -16.0),
        (154.0, -28.0),
        (151.0, -38.0),
        (140.0, -40.0),
        (129.0, -34.0),
        (116.0, -31.0),
        (113.0, -23.0),
    ],
    &[
        (-52.0, 59.0),
        (-43.0, 60.0),
        (-35.0, 68.0),
        (-39.0, 78.0),
        (-48.0, 83.0),
        (-58.0, 78.0),
        (-55.0, 68.0),
    ],
    &[
        (47.0, -13.0),
        (50.0, -16.0),
        (49.0, -24.0),
        (45.0, -25.0),
        (43.0, -17.0),
    ],
    &[
        (-8.0, 50.0),
        (-5.0, 50.0),
        (-3.0, 55.0),
        (-6.0, 58.0),
        (-8.0, 55.0),
    ],
];

#[cfg(test)]
mod tests {
    use bevy::prelude::{Quat, Transform, Vec3};

    use super::{
        camera_facing_globe_direction, cluster_stations, is_land, make_earth_texture,
        nearest_visible_station, orbit_camera, project_coordinates,
    };
    use crate::stations::Station;

    fn station(uuid: &str, latitude: f64, longitude: f64) -> Station {
        Station {
            uuid: uuid.to_owned(),
            name: "Test station".to_owned(),
            url: "https://radio.example/stream".to_owned(),
            url_resolved: String::new(),
            country: String::new(),
            country_code: String::new(),
            state: String::new(),
            language: String::new(),
            latitude,
            longitude,
            last_check_ok: Some(1),
        }
    }

    #[test]
    fn projection_maps_equator_longitude_and_poles_to_sphere() {
        let dateline = project_coordinates(0.0, -180.0, 2.0);
        assert!((dateline.x - 2.0).abs() < 1e-5);
        assert!(dateline.y.abs() < 1e-5);
        assert!(dateline.z.abs() < 1e-5);

        let north_pole = project_coordinates(90.0, 73.0, 2.0);
        assert!(north_pole.x.abs() < 1e-5);
        assert!(north_pole.y.abs() < 1e-5);
        assert!((north_pole.z - 2.0).abs() < 1e-5);
    }

    #[test]
    fn clusters_nearby_stations_and_keeps_separate_regions_apart() {
        let stations = [
            station("paris-1", 48.8566, 2.3522),
            station("paris-2", 48.91, 2.41),
            station("tokyo", 35.6762, 139.6503),
        ];

        let clusters = cluster_stations(&stations, 5.0);
        assert_eq!(clusters.len(), 2);
        assert!(clusters.iter().any(|cluster| cluster.count == 2));
        assert!(clusters.iter().any(|cluster| cluster.count == 1));
        assert!(
            clusters
                .iter()
                .all(|cluster| (cluster.position.length() - 1.0).abs() < 1e-5)
        );
    }

    #[test]
    fn clusters_wrap_across_the_dateline() {
        let stations = [station("west", 12.0, -179.7), station("east", 12.0, 179.7)];

        let clusters = cluster_stations(&stations, 5.0);
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].count, 2);
        assert!(clusters[0].position.x > 0.9);
    }

    #[test]
    fn reticle_selects_the_nearest_station_on_the_visible_hemisphere() {
        let stations = [
            station("center", 0.0, -180.0),
            station("edge", 0.0, -90.0),
            station("back", 0.0, 0.0),
        ];
        let directions = stations
            .iter()
            .map(|station| project_coordinates(station.latitude, station.longitude, 1.0))
            .collect::<Vec<_>>();
        let nearest = nearest_visible_station(&stations, &directions, Vec3::X).unwrap();
        assert_eq!(nearest.0.uuid, "center");
        assert!(nearest.2 > 0.99);
    }

    #[test]
    fn reticle_selects_the_philippines_instead_of_its_brazil_antipode() {
        let stations = [
            station("manila", 14.5995, 120.9842),
            station("brasilia", -15.7939, -47.8828),
        ];
        let directions = stations
            .iter()
            .map(|station| project_coordinates(station.latitude, station.longitude, 1.0))
            .collect::<Vec<_>>();
        let camera_forward = -directions[0];
        let local_viewer_direction = camera_facing_globe_direction(Quat::IDENTITY, camera_forward);
        let nearest =
            nearest_visible_station(&stations, &directions, local_viewer_direction).unwrap();

        assert_eq!(nearest.0.uuid, "manila");
    }

    #[test]
    fn camera_orbits_horizontally_and_vertically_without_roll() {
        let mut camera = Transform::from_xyz(0.0, 0.0, 7.5).looking_at(Vec3::ZERO, Vec3::Y);
        orbit_camera(
            &mut camera,
            -std::f32::consts::FRAC_PI_2,
            std::f32::consts::FRAC_PI_4,
        );

        assert!(camera.translation.x < -5.0);
        assert!(camera.translation.y > 0.0);
        assert!((camera.translation.length() - 7.5).abs() < 1e-5);
        assert!(
            camera
                .forward()
                .as_vec3()
                .dot(-camera.translation.normalize())
                > 0.999
        );
    }

    #[test]
    fn embedded_country_map_has_expected_dimensions_and_colors() {
        assert!(is_land(-100.0, 40.0));
        assert!(!is_land(-140.0, 0.0));
        let image = make_earth_texture();
        assert_eq!(image.texture_descriptor.size.width, 4096);
        assert_eq!(image.texture_descriptor.size.height, 2048);
        let pixels = image.data.as_ref().unwrap();
        assert_eq!(pixels.len(), 4096 * 2048 * 4);
        let land_offset = (568 * 4096 + 910) * 4;
        let ocean_offset = (1024 * 4096 + 455) * 4;
        assert!(pixels[land_offset + 1] > pixels[land_offset + 2]);
        assert!(pixels[ocean_offset + 2] > pixels[ocean_offset + 1]);
    }
}
