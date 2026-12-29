use std::{
    collections::{HashMap, HashSet},
    io,
    sync::{Mutex, OnceLock},
    thread,
    time::Duration,
};

use bevy::prelude::*;
use rand::seq::SliceRandom;
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::{AppResult, USER_AGENT, storage::StationStore};

const SERVER_DISCOVERY_URL: &str = "https://all.api.radio-browser.info/json/servers";
const STATION_LIMIT: &str = "100000";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub struct Station {
    pub uuid: String,
    pub name: String,
    pub url: String,
    pub url_resolved: String,
    pub country: String,
    pub country_code: String,
    pub state: String,
    pub language: String,
    pub latitude: f64,
    pub longitude: f64,
    pub last_check_ok: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DirectoryPhase {
    #[default]
    Starting,
    Refreshing,
    Ready,
    Offline,
}

#[derive(Resource)]
pub struct DirectoryState {
    pub phase: DirectoryPhase,
    pub station_count: usize,
    pub message: String,
}

#[derive(Resource, Default)]
pub struct StationCatalog {
    pub stations: Vec<Station>,
    pub revision: u64,
}

#[derive(Resource, Default)]
pub struct StationSelection {
    pub center_uuid: Option<String>,
    pub selected_uuid: Option<String>,
    pub stations: Vec<Station>,
    pub revision: u64,
}

impl Default for DirectoryState {
    fn default() -> Self {
        Self {
            phase: DirectoryPhase::Starting,
            station_count: 0,
            message: "Opening the local station cache…".to_owned(),
        }
    }
}

#[derive(Resource)]
pub struct DirectoryEvents(Mutex<UnboundedReceiver<DirectoryEvent>>);

enum DirectoryEvent {
    CacheLoaded(Vec<Station>),
    RefreshStarted,
    Refreshed {
        stations: Vec<Station>,
        server: String,
    },
    Failed(String),
}

#[derive(Deserialize)]
struct ApiServer {
    name: String,
}

pub fn start_service(mut commands: Commands) {
    let (sender, receiver) = mpsc::unbounded_channel();
    commands.insert_resource(DirectoryState::default());
    commands.insert_resource(StationCatalog::default());
    commands.insert_resource(StationSelection::default());
    commands.insert_resource(DirectoryEvents(Mutex::new(receiver)));

    let worker_events = sender.clone();
    if let Err(error) = thread::Builder::new()
        .name("airglobe-radio-browser".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = worker_events.send(DirectoryEvent::Failed(format!(
                        "Could not start the station service: {error}"
                    )));
                    return;
                }
            };

            if let Err(error) = runtime.block_on(refresh_service(worker_events.clone())) {
                let _ = worker_events.send(DirectoryEvent::Failed(error.to_string()));
            }
        })
    {
        let _ = sender.send(DirectoryEvent::Failed(format!(
            "Could not start the station worker: {error}"
        )));
    }
}

pub fn receive_events(
    events: Res<DirectoryEvents>,
    mut directory: ResMut<DirectoryState>,
    mut catalog: ResMut<StationCatalog>,
) {
    let mut receiver = match events.0.lock() {
        Ok(receiver) => receiver,
        Err(_) => {
            bevy::log::error!("Station directory event channel became unavailable.");
            directory.phase = DirectoryPhase::Offline;
            directory.message = "The station service stopped unexpectedly.".to_owned();
            return;
        }
    };

    loop {
        match receiver.try_recv() {
            Ok(DirectoryEvent::CacheLoaded(stations)) => {
                directory.station_count = stations.len();
                if !stations.is_empty() {
                    directory.message = format!(
                        "Loaded {} mapped stations from this device.",
                        stations.len()
                    );
                    catalog.stations = stations;
                    catalog.revision = catalog.revision.wrapping_add(1);
                }
            }
            Ok(DirectoryEvent::RefreshStarted) => {
                directory.phase = DirectoryPhase::Refreshing;
                directory.message = "Discovering Radio Browser servers…".to_owned();
            }
            Ok(DirectoryEvent::Refreshed { stations, server }) => {
                directory.phase = DirectoryPhase::Ready;
                directory.station_count = stations.len();
                directory.message = format!("Updated from {server}.");
                catalog.stations = stations;
                catalog.revision = catalog.revision.wrapping_add(1);
            }
            Ok(DirectoryEvent::Failed(message)) => {
                directory.phase = DirectoryPhase::Offline;
                directory.message = if directory.station_count > 0 {
                    format!(
                        "Showing {} cached stations. Refresh failed: {message}",
                        directory.station_count
                    )
                } else {
                    format!("Could not load stations: {message}")
                };
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                if matches!(
                    directory.phase,
                    DirectoryPhase::Starting | DirectoryPhase::Refreshing
                ) {
                    directory.phase = DirectoryPhase::Offline;
                    directory.message =
                        "The station service stopped before the directory loaded.".to_owned();
                }
                break;
            }
        }
    }
}

async fn refresh_service(events: UnboundedSender<DirectoryEvent>) -> AppResult<()> {
    let mut store = StationStore::open()?;
    let mut cached_stations = store.load_stations()?;
    let skipped_cached = remove_country_mismatches(&mut cached_stations);
    if skipped_cached > 0 {
        bevy::log::warn!(
            "Ignored {skipped_cached} cached stations with coordinates far outside their reported country."
        );
    }
    let _ = events.send(DirectoryEvent::CacheLoaded(cached_stations));
    let _ = events.send(DirectoryEvent::RefreshStarted);

    let client = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;
    let (server, stations) = fetch_stations(&client).await?;
    store.replace_stations(&stations)?;
    let _ = events.send(DirectoryEvent::Refreshed { stations, server });
    Ok(())
}

async fn fetch_stations(client: &Client) -> AppResult<(String, Vec<Station>)> {
    let servers = client
        .get(SERVER_DISCOVERY_URL)
        .send()
        .await?
        .error_for_status()?
        .json::<Vec<ApiServer>>()
        .await?;
    let mut known_hosts = HashSet::new();
    let mut servers = servers
        .into_iter()
        .filter_map(|server| {
            let url = server_url(&server.name)?;
            let host = url.host_str()?.to_owned();
            known_hosts.insert(host).then_some(url)
        })
        .collect::<Vec<_>>();

    if servers.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Radio Browser did not advertise any valid API servers.",
        )
        .into());
    }

    servers.shuffle(&mut rand::rng());
    let mut errors = Vec::new();
    for server in servers {
        match fetch_from_server(client, &server).await {
            Ok(stations) => {
                let name = server
                    .host_str()
                    .ok_or_else(|| io::Error::other("Discovered API server has no hostname."))?
                    .to_owned();
                return Ok((name, stations));
            }
            Err(error) => errors.push(format!(
                "{}: {error}",
                server.host_str().unwrap_or("unknown server")
            )),
        }
    }

    Err(io::Error::other(format!(
        "Every discovered Radio Browser server failed: {}",
        errors.join("; ")
    ))
    .into())
}

fn server_url(name: &str) -> Option<Url> {
    let host = name.trim().trim_end_matches('.');
    if !host.ends_with(".api.radio-browser.info") {
        return None;
    }
    let url = Url::parse(&format!("https://{host}")).ok()?;
    (url.host_str()
        .is_some_and(|parsed| parsed.eq_ignore_ascii_case(host))
        && url.path() == "/"
        && url.query().is_none())
    .then_some(url)
}

async fn fetch_from_server(client: &Client, server: &Url) -> AppResult<Vec<Station>> {
    let raw_stations = client
        .get(server.join("json/stations/search")?)
        .query(&[
            ("has_geo_info", "true"),
            ("hidebroken", "true"),
            ("limit", STATION_LIMIT),
        ])
        .send()
        .await?
        .error_for_status()?
        .json::<Vec<Value>>()
        .await?;
    let stations = parse_stations(&raw_stations);
    if stations.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Server returned no stations with valid coordinates.",
        )
        .into());
    }
    Ok(stations)
}

fn parse_stations(raw_stations: &[Value]) -> Vec<Station> {
    let mut stations = raw_stations.iter().filter_map(parse_station).collect();
    let skipped = remove_country_mismatches(&mut stations);
    if skipped > 0 {
        bevy::log::warn!(
            "Ignored {skipped} stations with coordinates far outside their reported country."
        );
    }
    stations
}

fn parse_station(value: &Value) -> Option<Station> {
    let uuid = string_field(value, "stationuuid");
    let name = string_field(value, "name");
    let url = string_field(value, "url");
    let url_resolved = string_field(value, "url_resolved");
    let latitude = value.get("geo_lat")?.as_f64()?;
    let longitude = value.get("geo_long")?.as_f64()?;
    let last_check_ok = value
        .get("lastcheckok")
        .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()));

    if uuid.is_empty()
        || name.is_empty()
        || (url.is_empty() && url_resolved.is_empty())
        || !latitude.is_finite()
        || !longitude.is_finite()
        || !(-90.0..=90.0).contains(&latitude)
        || !(-180.0..=180.0).contains(&longitude)
        || last_check_ok == Some(0)
    {
        return None;
    }

    Some(Station {
        uuid,
        name,
        url,
        url_resolved,
        country: string_field(value, "country"),
        country_code: string_field(value, "countrycode"),
        state: string_field(value, "state"),
        language: string_field(value, "language"),
        latitude,
        longitude,
        last_check_ok,
    })
}

fn string_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn remove_country_mismatches(stations: &mut Vec<Station>) -> usize {
    let original_len = stations.len();
    stations.retain(country_bounds_match);
    original_len - stations.len()
}

fn country_bounds_match(station: &Station) -> bool {
    let code = station.country_code.to_ascii_uppercase();
    let Some(bounds) = country_bounds().get(&code) else {
        return true;
    };

    const ISLAND_AND_BORDER_TOLERANCE_DEGREES: f64 = 1.0;
    station.longitude >= bounds.min_longitude - ISLAND_AND_BORDER_TOLERANCE_DEGREES
        && station.longitude <= bounds.max_longitude + ISLAND_AND_BORDER_TOLERANCE_DEGREES
        && station.latitude >= bounds.min_latitude - ISLAND_AND_BORDER_TOLERANCE_DEGREES
        && station.latitude <= bounds.max_latitude + ISLAND_AND_BORDER_TOLERANCE_DEGREES
}

#[derive(Clone, Copy)]
struct CountryBounds {
    min_longitude: f64,
    max_longitude: f64,
    min_latitude: f64,
    max_latitude: f64,
}

impl CountryBounds {
    fn include(&mut self, longitude: f64, latitude: f64) {
        self.min_longitude = self.min_longitude.min(longitude);
        self.max_longitude = self.max_longitude.max(longitude);
        self.min_latitude = self.min_latitude.min(latitude);
        self.max_latitude = self.max_latitude.max(latitude);
    }
}

fn country_bounds() -> &'static HashMap<String, CountryBounds> {
    static COUNTRY_BOUNDS: OnceLock<HashMap<String, CountryBounds>> = OnceLock::new();
    COUNTRY_BOUNDS.get_or_init(|| {
        let boundaries: Value =
            serde_json::from_str(include_str!("../assets/ne_110m_admin_0_countries.geojson"))
                .expect("embedded Natural Earth country boundaries must be valid JSON");
        let features = boundaries
            .get("features")
            .and_then(Value::as_array)
            .expect("embedded Natural Earth data must contain country features");

        let mut countries = HashMap::new();
        for feature in features {
            let Some(code) = feature
                .get("properties")
                .and_then(|properties| properties.get("ISO_A2_EH"))
                .and_then(Value::as_str)
                .filter(|code| code.len() == 2)
            else {
                continue;
            };
            let Some(coordinates) = feature
                .get("geometry")
                .and_then(|geometry| geometry.get("coordinates"))
            else {
                continue;
            };
            let mut bounds = None;
            collect_coordinate_bounds(coordinates, &mut bounds);
            let Some(bounds) = bounds else {
                continue;
            };

            countries
                .entry(code.to_owned())
                .and_modify(|existing: &mut CountryBounds| {
                    existing.include(bounds.min_longitude, bounds.min_latitude);
                    existing.include(bounds.max_longitude, bounds.max_latitude);
                })
                .or_insert(bounds);
        }
        countries
    })
}

fn collect_coordinate_bounds(coordinates: &Value, bounds: &mut Option<CountryBounds>) {
    let Some(values) = coordinates.as_array() else {
        return;
    };
    if values.len() >= 2 {
        if let (Some(longitude), Some(latitude)) = (values[0].as_f64(), values[1].as_f64()) {
            match bounds {
                Some(bounds) => bounds.include(longitude, latitude),
                None => {
                    *bounds = Some(CountryBounds {
                        min_longitude: longitude,
                        max_longitude: longitude,
                        min_latitude: latitude,
                        max_latitude: latitude,
                    });
                }
            }
            return;
        }
    }
    for value in values {
        collect_coordinate_bounds(value, bounds);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{parse_stations, server_url};

    #[test]
    fn accepts_only_discovered_radio_browser_hosts() {
        assert_eq!(
            server_url("de1.api.radio-browser.info").unwrap().as_str(),
            "https://de1.api.radio-browser.info/"
        );
        assert!(server_url("radio-browser.info.attacker.example").is_none());
    }

    #[test]
    fn skips_missing_invalid_and_broken_station_locations() {
        let raw = vec![
            json!({
                "stationuuid": "good",
                "name": "Mapped radio",
                "url": "https://radio.example/live",
                "geo_lat": 48.2,
                "geo_long": 16.3,
                "lastcheckok": 1
            }),
            json!({
                "stationuuid": "missing-coordinates",
                "name": "Unmapped radio",
                "url": "https://radio.example/unmapped"
            }),
            json!({
                "stationuuid": "out-of-range",
                "name": "Invalid radio",
                "url": "https://radio.example/invalid",
                "geo_lat": 91.0,
                "geo_long": 16.3
            }),
            json!({
                "stationuuid": "broken",
                "name": "Broken radio",
                "url": "https://radio.example/broken",
                "geo_lat": 48.2,
                "geo_long": 16.3,
                "lastcheckok": 0
            }),
        ];

        let stations = parse_stations(&raw);
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].uuid, "good");
        assert_eq!(stations[0].latitude, 48.2);
    }

    #[test]
    fn rejects_coordinates_far_outside_the_reported_country() {
        let raw = vec![
            json!({
                "stationuuid": "philippines",
                "name": "Manila radio",
                "url": "https://radio.example/live",
                "countrycode": "PH",
                "geo_lat": 12.8797,
                "geo_long": 121.774,
                "lastcheckok": 1
            }),
            json!({
                "stationuuid": "misplaced",
                "name": "Misplaced Philippines radio",
                "url": "https://radio.example/misplaced",
                "countrycode": "PH",
                "geo_lat": -15.0,
                "geo_long": -47.0,
                "lastcheckok": 1
            }),
        ];

        let stations = parse_stations(&raw);
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].uuid, "philippines");
    }
}
