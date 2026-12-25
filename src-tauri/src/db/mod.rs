//! SQLite access. All queries go through [`Db::call`], which runs on Tokio's blocking pool
//! so the async runtime (and therefore the UI) never waits on disk I/O.

// Chats, projects, usage and memory: the desktop app's (the phone app only stores its paired hosts and settings).
#[cfg(feature = "desktop")]
pub mod chat;
#[cfg(feature = "desktop")]
pub mod groups;
#[cfg(feature = "desktop")]
pub mod memories;
pub mod migrations;
#[cfg(feature = "desktop")]
pub mod projects;
#[cfg(feature = "desktop")]
pub mod providers;
pub mod remote;
pub mod settings;
#[cfg(feature = "desktop")]
pub mod subagents;
#[cfg(feature = "desktop")]
pub mod threads;
#[cfg(feature = "desktop")]
pub mod usage;

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::Connection;

use crate::error::{AppError, AppResult};

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    /// Open (or create) the database file, configure it and apply pending migrations.
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut conn = Connection::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        configure(&conn, true)?;
        migrations::apply(&mut conn)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for suffix in ["-wal", "-shm"] {
                let sidecar = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
                if sidecar.exists() {
                    let _ = std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o600));
                }
            }
        }
        Ok(Self::from_conn(conn))
    }

    /// In-memory database with the full schema (tests).
    pub fn open_in_memory() -> AppResult<Self> {
        let mut conn = Connection::open_in_memory()?;
        configure(&conn, false)?;
        migrations::apply(&mut conn)?;
        Ok(Self::from_conn(conn))
    }

    fn from_conn(conn: Connection) -> Self {
        Self { conn: Arc::new(Mutex::new(conn)) }
    }

    /// Synchronous access, for startup code that runs before the async runtime is relevant.
    pub fn blocking<F, T>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T>,
    {
        let mut guard = self.conn.lock().map_err(|_| AppError::Other("database mutex poisoned".into()))?;
        f(&mut guard)
    }

    /// Run `f` with exclusive access to the connection on the blocking thread pool.
    pub async fn call<F, T>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| AppError::Other("database mutex poisoned".into()))?;
            f(&mut guard)
        })
        .await?
    }
}

fn configure(conn: &Connection, file_backed: bool) -> AppResult<()> {
    // Set `busy_timeout` BEFORE `journal_mode = WAL`: changing/checking WAL takes a brief lock and must wait
    // rather than failing immediately with `SQLITE_BUSY` when another process (e.g. `--mcp-memory`) is writing.
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;",
    )?;
    if file_backed {
        // 16 MiB page cache + 64 MiB mmap speed up history/FTS5/dashboard reads on large databases.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -16000;
             PRAGMA mmap_size = 67108864;
             PRAGMA wal_autocheckpoint = 1000;",
        )?;
    } else {
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn call_runs_on_blocking_pool() {
        let db = Db::open_in_memory().expect("open");
        let fk: i64 = db.call(|c| Ok(c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?)).await.expect("query");
        assert_eq!(fk, 1);
        let timeout: i64 =
            db.call(|c| Ok(c.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?)).await.expect("timeout");
        assert_eq!(timeout, 5000);
    }

    #[tokio::test]
    async fn file_backed_db_enables_wal_and_busy_timeout() {
        let dir = std::env::temp_dir().join(format!("neuron-db-wal-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db = Db::open(&dir.join("test.db")).expect("open file db");
        let (mode, timeout, cache_size): (String, i64, i64) = db
            .call(|c| {
                let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
                let timeout: i64 = c.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
                let cache_size: i64 = c.query_row("PRAGMA cache_size", [], |r| r.get(0))?;
                Ok((mode, timeout, cache_size))
            })
            .await
            .expect("pragmas");
        assert_eq!(mode.to_lowercase(), "wal");
        assert_eq!(timeout, 5000);
        assert_eq!(cache_size, -16000);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
