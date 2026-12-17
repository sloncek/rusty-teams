use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::error::Result;
use crate::store::Store;
use crate::time::{from_millis, to_millis};

impl Store {
    /// Read a single metadata value without opening or migrating the cached database.
    pub fn read_meta_from_path(path: &std::path::Path, key: &str) -> Result<Option<String>> {
        let connection = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        Ok(connection
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        if let Some(home) = self.app_settings_store(key) {
            return home.meta(key);
        }
        let connection = self.read()?;
        Ok(connection
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        if let Some(home) = self.app_settings_store(key) {
            return home.set_meta(key, value);
        }
        let connection = self.lock()?;
        connection.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn meta_time(&self, key: &str) -> Result<Option<DateTime<Utc>>> {
        Ok(self
            .meta(key)?
            .and_then(|value| value.parse().ok())
            .map(from_millis))
    }

    pub fn set_meta_time(&self, key: &str, time: DateTime<Utc>) -> Result<()> {
        self.set_meta(key, &to_millis(time).to_string())
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;

    #[test]
    fn reads_existing_identity_without_creating_a_missing_database() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cache.sqlite3");
        assert!(Store::read_meta_from_path(&path, "me_user_id").is_err());
        assert!(!path.exists());
        let store = Store::open(&path).unwrap();
        store.set_meta("me_user_id", "synthetic-id").unwrap();
        drop(store);
        assert_eq!(
            Store::read_meta_from_path(&path, "me_user_id")
                .unwrap()
                .as_deref(),
            Some("synthetic-id")
        );
        assert_eq!(Store::read_meta_from_path(&path, "missing").unwrap(), None);
    }
}
