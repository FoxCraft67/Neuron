//! Desktop app diagnostics: log file, panic hook, and the marker telling the next start that Neuron did not quit
//! normally (crash, killed process).

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

const LOG_FILE: &str = "neuron.log";
const SESSION_FILE: &str = "session.json";

/// `<data_dir>/logs`: `neuron.log` for this run, `neuron.log.1` for the previous one.
pub fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// Log file of this run; the previous run's log is kept next to it (the one that tells why it ended).
/// Windows: the file can't be renamed or rewritten while its run is going on, so a second launch (handed over to the
/// running instance) has no log file instead of erasing the running instance's one — and, a launch later, its log.1.
pub fn open_log(data_dir: &Path) -> Option<File> {
    let dir = log_dir(data_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok()?;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    fs::create_dir_all(&dir).ok()?;
    let current = dir.join(LOG_FILE);
    let _ = fs::rename(&current, dir.join(format!("{LOG_FILE}.1")));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// `FILE_SHARE_READ`: readable while Neuron runs, but neither renamed, deleted nor opened for writing.
        const SHARE_READ: u32 = 0x1;
        options.share_mode(SHARE_READ);
    }
    options.open(current).ok()
}

/// Panics end in an abort (release profile): logged first, so that they are in `neuron.log`.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: "panic", "{info}\n{}", std::backtrace::Backtrace::force_capture());
        default(info);
    }));
}

/// Running session, written at start and removed on a normal exit.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    version: String,
    pid: u32,
    /// Unix time, seconds.
    started_at: u64,
}

/// The previous run ended without quitting normally (shown once at the next start).
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrashReport {
    pub version: String,
    /// Unix time of the crashed run's start, in ms.
    #[ts(type = "number")]
    pub started_at: u64,
    /// Its log (`neuron.log.1`).
    pub log_path: String,
}

static PREVIOUS: Mutex<Option<CrashReport>> = Mutex::new(None);

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether a session left behind ended abnormally: not if the machine restarted since it started (shutdown and
/// logout end apps without a normal exit).
fn crashed(previous: &Session, boot_time: u64) -> bool {
    boot_time == 0 || previous.started_at >= boot_time
}

/// Start of the app: remembers whether the previous run crashed, then marks this one as running.
pub fn begin_session(data_dir: &Path) {
    let path = data_dir.join(SESSION_FILE);
    let previous = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Session>(&b).ok());
    if let Some(previous) = previous.filter(|p| crashed(p, sysinfo::System::boot_time())) {
        tracing::warn!(version = %previous.version, pid = previous.pid, "previous run did not exit normally");
        *PREVIOUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(CrashReport {
            version: previous.version,
            started_at: previous.started_at * 1000,
            log_path: log_dir(data_dir).join(format!("{LOG_FILE}.1")).display().to_string(),
        });
    }
    let session =
        Session { version: env!("CARGO_PKG_VERSION").into(), pid: std::process::id(), started_at: unix_now() };
    if let Err(err) = serde_json::to_vec(&session).map_err(std::io::Error::other).and_then(|b| fs::write(&path, b)) {
        tracing::warn!(%err, "session marker not written");
    }
}

/// Normal exit: the next start has nothing to report.
pub fn end_session(data_dir: &Path) {
    let _ = fs::remove_file(data_dir.join(SESSION_FILE));
}

/// The previous run's crash, once.
pub fn take_crash() -> Option<CrashReport> {
    PREVIOUS.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reboot_is_not_a_crash() {
        let session = Session { version: "0.2.11".into(), pid: 1, started_at: 1_000 };
        assert!(crashed(&session, 900), "started after boot, no normal exit");
        assert!(!crashed(&session, 1_100), "machine restarted since");
        assert!(crashed(&session, 0), "unknown boot time");
    }

    #[cfg(windows)]
    #[test]
    fn second_launch_keeps_the_running_log() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("neuron-diag-{}", uuid::Uuid::new_v4()));
        let mut running = open_log(&dir).unwrap();
        writeln!(running, "running").unwrap();
        assert!(open_log(&dir).is_none(), "second launch got the log file");
        assert_eq!(fs::read_to_string(log_dir(&dir).join(LOG_FILE)).unwrap(), "running\n");
        drop(running);
        assert!(open_log(&dir).is_some(), "next run after a normal exit");
        assert_eq!(fs::read_to_string(log_dir(&dir).join(format!("{LOG_FILE}.1"))).unwrap(), "running\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_round_trip() {
        let dir = std::env::temp_dir().join(format!("neuron-diag-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        begin_session(&dir);
        assert!(dir.join(SESSION_FILE).exists());
        end_session(&dir);
        assert!(!dir.join(SESSION_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
