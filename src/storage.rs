use std::fs;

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
             CREATE INDEX IF NOT EXISTS idx_stations_coordinates ON stations(latitude, longitude);",
        )?;
        Ok(Self { connection })
    }

    pub fn station_count(&self) -> AppResult<usize> {
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM stations", [], |row| row.get(0))?;
        usize::try_from(count).map_err(Into::into)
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
        assert_eq!(store.station_count().unwrap(), 1);

        assert!(store.replace_stations(&[station.clone(), station]).is_err());
        assert_eq!(store.station_count().unwrap(), 1);

        store.replace_stations(&[]).unwrap();
        assert_eq!(store.station_count().unwrap(), 0);
    }
}
