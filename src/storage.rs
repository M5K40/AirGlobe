use std::{fs, time::Duration};

use directories::ProjectDirs;
use rusqlite::{Connection, params};

use crate::{AppResult, stations::Station};

pub struct StationStore {
    connection: Connection,
}

impl StationStore {
    pub fn open() -> AppResult<Self> {
        let project_dirs = ProjectDirs::from("com", "airglobe", "Airglobe")
            .ok_or_else(|| std::io::Error::other("Could not locate the app data directory."))?;
        fs::create_dir_all(project_dirs.data_dir())?;
        Self::from_connection(Connection::open(
            project_dirs.data_dir().join("stations.sqlite3"),
        )?)
    }

    fn from_connection(connection: Connection) -> AppResult<Self> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS stations (
                 station_uuid TEXT PRIMARY KEY NOT NULL,
                 name TEXT NOT NULL,
                 url TEXT NOT NULL,
                 url_resolved TEXT NOT NULL,
                 country TEXT NOT NULL,
                 country_code TEXT NOT NULL,
                 state TEXT NOT NULL,
                 language TEXT NOT NULL,
                 latitude REAL NOT NULL CHECK(latitude BETWEEN -90 AND 90),
                 longitude REAL NOT NULL CHECK(longitude BETWEEN -180 AND 180),
                 last_check_ok INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_stations_name ON stations(name COLLATE NOCASE);
             CREATE INDEX IF NOT EXISTS idx_stations_country_code ON stations(country_code);
             CREATE INDEX IF NOT EXISTS idx_stations_coordinates ON stations(latitude, longitude);
             CREATE TABLE IF NOT EXISTS favorites (
                 station_uuid TEXT PRIMARY KEY NOT NULL
             );
             CREATE TABLE IF NOT EXISTS recently_played (
                 station_uuid TEXT PRIMARY KEY NOT NULL,
                 played_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_recently_played_at
                 ON recently_played(played_at DESC);",
        )?;
        Ok(Self { connection })
    }

    pub fn load_stations(&self) -> AppResult<Vec<Station>> {
        let mut statement = self.connection.prepare(
            "SELECT station_uuid, name, url, url_resolved, country, country_code,
                    state, language, latitude, longitude, last_check_ok
             FROM stations",
        )?;
        let stations = statement
            .query_map([], |row| {
                Ok(Station {
                    uuid: row.get(0)?,
                    name: row.get(1)?,
                    url: row.get(2)?,
                    url_resolved: row.get(3)?,
                    country: row.get(4)?,
                    country_code: row.get(5)?,
                    state: row.get(6)?,
                    language: row.get(7)?,
                    latitude: row.get(8)?,
                    longitude: row.get(9)?,
                    last_check_ok: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(stations)
    }

    pub fn replace_stations(&mut self, stations: &[Station]) -> AppResult<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM stations", [])?;
        {
            let mut statement = transaction.prepare_cached(
                "INSERT INTO stations (
                    station_uuid, name, url, url_resolved, country, country_code,
                    state, language, latitude, longitude, last_check_ok
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for station in stations {
                statement.execute(params![
                    station.uuid,
                    station.name,
                    station.url,
                    station.url_resolved,
                    station.country,
                    station.country_code,
                    station.state,
                    station.language,
                    station.latitude,
                    station.longitude,
                    station.last_check_ok,
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn load_saved_ids(&self) -> AppResult<(Vec<String>, Vec<String>)> {
        let favorites = {
            let mut statement = self
                .connection
                .prepare("SELECT station_uuid FROM favorites ORDER BY station_uuid")?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let recent = {
            let mut statement = self.connection.prepare(
                "SELECT station_uuid FROM recently_played
                 ORDER BY played_at DESC, station_uuid
                 LIMIT 50",
            )?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok((favorites, recent))
    }

    pub fn toggle_favorite(&mut self, station_uuid: &str) -> AppResult<()> {
        let removed = self.connection.execute(
            "DELETE FROM favorites WHERE station_uuid = ?1",
            [station_uuid],
        )?;
        if removed == 0 {
            self.connection.execute(
                "INSERT INTO favorites (station_uuid) VALUES (?1)",
                [station_uuid],
            )?;
        }
        Ok(())
    }

    pub fn record_played(&mut self, station_uuid: &str) -> AppResult<()> {
        let played_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64;
        self.connection.execute(
            "INSERT INTO recently_played (station_uuid, played_at) VALUES (?1, ?2)
             ON CONFLICT(station_uuid) DO UPDATE SET played_at = excluded.played_at",
            params![station_uuid, played_at],
        )?;
        self.connection.execute(
            "DELETE FROM recently_played
             WHERE station_uuid NOT IN (
                 SELECT station_uuid FROM recently_played
                 ORDER BY played_at DESC, station_uuid LIMIT 50
             )",
            [],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::stations::Station;

    use super::StationStore;

    #[test]
    fn replacing_station_cache_is_atomic() {
        let mut store =
            StationStore::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let station = Station {
            uuid: "station-1".to_owned(),
            name: "Mapped radio".to_owned(),
            url: "https://radio.example/live".to_owned(),
            url_resolved: String::new(),
            country: "Austria".to_owned(),
            country_code: "AT".to_owned(),
            state: "Vienna".to_owned(),
            language: "German".to_owned(),
            latitude: 48.2,
            longitude: 16.3,
            last_check_ok: Some(1),
        };

        store
            .replace_stations(std::slice::from_ref(&station))
            .unwrap();
        assert_eq!(store.load_stations().unwrap().len(), 1);

        assert!(store.replace_stations(&[station.clone(), station]).is_err());
        assert_eq!(store.load_stations().unwrap().len(), 1);

        store.replace_stations(&[]).unwrap();
        assert!(store.load_stations().unwrap().is_empty());
    }

    #[test]
    fn favorites_toggle_and_recent_stations_persist() {
        let mut store =
            StationStore::from_connection(Connection::open_in_memory().unwrap()).unwrap();

        store.toggle_favorite("favorite-1").unwrap();
        store.record_played("played-1").unwrap();
        assert_eq!(
            store.load_saved_ids().unwrap(),
            (vec!["favorite-1".to_owned()], vec!["played-1".to_owned()])
        );

        store.toggle_favorite("favorite-1").unwrap();
        assert!(store.load_saved_ids().unwrap().0.is_empty());
    }
}
