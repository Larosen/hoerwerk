//! SQLite – the same file, schema and migrations as the Python version (contract/schema.sql).
//! One connection behind a mutex: Hörwerk writes a few times per second at most, SQLite serialises writers anyway.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001.sql"),
    include_str!("../migrations/0002.sql"),
    include_str!("../migrations/0003.sql"),
    include_str!("../migrations/0004.sql"),
    include_str!("../migrations/0005.sql"),
    include_str!("../migrations/0006.sql"),
    include_str!("../migrations/0007.sql"),
    include_str!("../migrations/0008.sql"),
];

#[derive(Clone)]
pub struct Db {
    conn: std::sync::Arc<Mutex<Connection>>,
    /// the file, for a second look at it that keeps nobody waiting (None: in memory, for tests)
    path: Option<std::path::PathBuf>,
}

pub type Result<T> = rusqlite::Result<T>;

impl Db {
    pub fn open(path: &Path) -> std::result::Result<Self, String> {
        let new = !path.exists();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if new {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)); // API keys inside
        }
        conn.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| e.to_string())?;
        let db = Db {
            conn: std::sync::Arc::new(Mutex::new(conn)),
            path: Some(path.to_path_buf()),
        };
        db.migrate()?;
        if new {
            // when this install began: defaults that change later can tell a new install from an older one
            let _ = db.put("installed", &serde_json::json!(crate::text::now()));
        }
        Ok(db)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        let db = Db {
            conn: std::sync::Arc::new(Mutex::new(Connection::open_in_memory().unwrap())),
            path: None,
        };
        db.migrate().unwrap();
        db
    }

    fn migrate(&self) -> std::result::Result<(), String> {
        let mut c = self.lock();
        let version: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if version as usize > MIGRATIONS.len() {
            return Err(format!(
                "Database is newer (version {version}) than this program – please update / Datenbank ist neuer als dieses Programm"
            ));
        }
        for (n, script) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = c.transaction().map_err(|e| e.to_string())?;
            // statement by statement, as the Python version runs them
            for stmt in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                tx.execute(stmt, []).map_err(|e| format!("migration {}: {e}", n + 1))?;
            }
            tx.pragma_update(None, "user_version", (n + 1) as i64)
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The database is locked right now (for the watchdog).
    pub fn busy(&self) -> bool {
        matches!(self.conn.try_lock(), Err(std::sync::TryLockError::WouldBlock))
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A JSON document from the key/value table.
    pub fn get(&self, key: &str) -> Option<Value> {
        let c = self.lock();
        let text: Option<String> = c
            .query_row("SELECT value FROM kv WHERE key=?", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        text.and_then(|t| serde_json::from_str(&t).ok())
    }

    pub fn put(&self, key: &str, value: &Value) -> Result<()> {
        self.lock().execute(
            "INSERT INTO kv(key, value) VALUES(?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, compact(value)],
        )?;
        Ok(())
    }

    /// Move the WAL into the main file (SQLite does it every ~4 MB by itself; this keeps it short).
    pub fn checkpoint(&self) {
        let c = self.lock();
        if c.is_autocommit() {
            let _ = c.execute_batch("PRAGMA wal_checkpoint(PASSIVE)");
        }
    }

    /// A consistent copy of the whole database (also while it is in use) – for the daily snapshot. Over a connection of
    /// its own: writing the copy takes seconds on a slow disk, and every page needs the other one.
    pub fn backup(&self, target: &Path) -> std::result::Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = target.with_extension("db.tmp");
        let _ = std::fs::remove_file(&tmp);
        let copy = |c: &Connection| c.execute("VACUUM INTO ?", [tmp.display().to_string()]);
        let done = match &self.path {
            Some(path) => Connection::open(path).and_then(|c| {
                c.busy_timeout(std::time::Duration::from_secs(30))?;
                copy(&c)
            }),
            None => copy(&self.lock()),
        };
        let done = done
            .map_err(|e| e.to_string())
            .and_then(|_| {
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())
            })
            .and_then(|_| std::fs::rename(&tmp, target).map_err(|e| e.to_string()));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }

    /// Everything into the main file and close (the shutdown path).
    pub fn close(&self) {
        let c = self.lock();
        let _ = c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
    }
}

/// JSON as the Python version writes it: compact, UTF-8 kept.
pub fn compact(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_database_has_the_current_schema() {
        let db = Db::memory();
        let v: i64 = db.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        db.put("x", &serde_json::json!({"ä": 1})).unwrap();
        assert_eq!(db.get("x").unwrap()["ä"], 1);
    }

    #[test]
    fn the_daily_copy_keeps_nobody_waiting_and_waits_for_nobody() {
        let dir = std::env::temp_dir().join(format!("hw-db-{}", rand::random::<u32>()));
        let db = Db::open(&dir.join("hoerwerk.db")).unwrap();
        db.put("x", &serde_json::json!(1)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let held = db.lock(); // somebody works with the database
        let (other, target) = (db.clone(), dir.join("copy.db"));
        std::thread::spawn(move || tx.send(other.backup(&target)));
        let done = rx.recv_timeout(std::time::Duration::from_secs(5));
        drop(held);
        assert_eq!(done, Ok(Ok(())));
        assert_eq!(
            Db::open(&dir.join("copy.db")).unwrap().get("x"),
            Some(serde_json::json!(1))
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
