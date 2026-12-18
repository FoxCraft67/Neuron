//! Start of the desktop app, before Tauri builds its windows.
//!
//! After an update (0.2.11 â†’ 0.2.12), the relaunched app stayed stuck forever creating the WebView2 of its main
//! window: hidden window, `setup` never reached, and every later launch handed over to it through the single
//! instance plugin, then quit â€” Neuron looked impossible to start. The previous process had just been killed by the
//! installer and its WebView2 (same user data folder) was probably still going away. Hence:
//! - [`wait_for_previous`]: waits for the WebView2 left behind by a Neuron that is gone (Windows), and for the stuck
//!   instance when this one was started by the watchdog;
//! - [`start_watchdog`]: a start that has not reached `setup` after [`STUCK_AFTER`] relaunches itself once and quits,
//!   so that it never holds the single instance lock without a window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
use sysinfo::UpdateKind;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Given to the relaunched app: pid of the stuck instance, to wait for before starting.
const WAIT_PID_ENV: &str = "NEURON_WAIT_PID";
/// Given to the relaunched app: if it gets stuck too, it quits without relaunching (no loop).
const RELAUNCHED_ENV: &str = "NEURON_RELAUNCHED";
/// Normal start: `setup` is reached well under a second (WebView2 cold start: a few seconds).
const STUCK_AFTER: Duration = Duration::from_secs(20);
/// At most this long for the WebView2 of a previous Neuron to go away.
#[cfg(windows)]
const WEBVIEW_WAIT: Duration = Duration::from_secs(5);
/// For the stuck instance to be gone (it quits right after relaunching).
const PID_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);
/// Exit code of a start given up by the watchdog.
const STUCK_EXIT_CODE: i32 = 4;

static SETUP_REACHED: AtomicBool = AtomicBool::new(false);

/// Before the log file is opened: the stuck instance (watchdog relaunch) still holds it.
pub fn wait_for_stuck_instance() {
    if let Some(pid) = std::env::var(WAIT_PID_ENV).ok().and_then(|v| v.parse::<u32>().ok()) {
        let mut system = System::new();
        wait_until(PID_WAIT, || !process_alive(&mut system, pid));
    }
}

/// WebView2 processes of a Neuron that is gone (killed by the installer, crashed) still using its data folder.
pub fn wait_for_previous() {
    #[cfg(windows)]
    {
        let mut system = System::new();
        let started = Instant::now();
        let mut found = orphan_webviews(&mut system);
        if found.is_empty() {
            return;
        }
        tracing::info!(pids = ?found, "waiting for the WebView2 of a previous Neuron");
        wait_until(WEBVIEW_WAIT, || {
            found = orphan_webviews(&mut system);
            found.is_empty()
        });
        let waited_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if found.is_empty() {
            tracing::info!(waited_ms, "previous WebView2 gone");
        } else {
            tracing::warn!(waited_ms, pids = ?found, "previous WebView2 still running, starting anyway");
        }
    }
}

/// Watches the start until [`setup_reached`].
pub fn start_watchdog() {
    let spawned = std::thread::Builder::new().name("start-watchdog".into()).spawn(|| {
        std::thread::sleep(STUCK_AFTER);
        if SETUP_REACHED.load(Ordering::Acquire) {
            return;
        }
        tracing::error!(after_s = STUCK_AFTER.as_secs(), "start stuck before setup (main window webview)");
        if std::env::var_os(RELAUNCHED_ENV).is_none() {
            relaunch();
        }
        std::process::exit(STUCK_EXIT_CODE);
    });
    if let Err(err) = spawned {
        tracing::warn!(%err, "start watchdog not running");
    }
}

/// First line of `setup`: the windows exist, the watchdog stands down.
pub fn setup_reached() {
    SETUP_REACHED.store(true, Ordering::Release);
}

/// Same executable and arguments (`--background` stays in the background); it waits for this process to be gone.
fn relaunch() {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            tracing::warn!(%err, "relaunch: executable not found");
            return;
        }
    };
    let spawned = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(RELAUNCHED_ENV, "1")
        .env(WAIT_PID_ENV, std::process::id().to_string())
        .spawn();
    match spawned {
        Ok(child) => tracing::warn!(pid = child.id(), "relaunched"),
        Err(err) => tracing::warn!(%err, "relaunch failed"),
    }
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() && started.elapsed() < limit {
        std::thread::sleep(POLL);
    }
}

fn process_alive(system: &mut System, pid: u32) -> bool {
    let pid = Pid::from_u32(pid);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    system.process(pid).is_some()
}

/// Browser processes of WebView2 started by an executable named like this one, whose parent is gone.
#[cfg(windows)]
fn orphan_webviews(system: &mut System) -> Vec<u32> {
    let Some(exe_name) =
        std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return Vec::new();
    };
    // Names and parents first (cheap), command lines of the WebView2 processes only.
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let webviews: Vec<Pid> = system
        .processes()
        .iter()
        .filter(|(_, p)| p.name().eq_ignore_ascii_case("msedgewebview2.exe"))
        .map(|(pid, _)| *pid)
        .collect();
    if webviews.is_empty() {
        return Vec::new();
    }
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&webviews),
        false,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
    );
    webviews
        .iter()
        .filter_map(|pid| system.process(*pid).map(|p| (pid, p)))
        .filter(|(_, p)| {
            let cmd: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            let parent_alive = p.parent().is_some_and(|parent| system.process(parent).is_some());
            lingering_browser(&cmd, &exe_name, parent_alive)
        })
        .map(|(pid, _)| pid.as_u32())
        .collect()
}

/// A WebView2 browser process (no `--type=`: renderers and utilities are its children) hosted by `exe_name`, left
/// behind by a host that is no longer running. A live host (Neuron already open, isolated dev build) is not waited for.
#[cfg_attr(not(windows), allow(dead_code))]
fn lingering_browser(cmd: &[String], exe_name: &str, parent_alive: bool) -> bool {
    let marker = format!("--webview-exe-name={}", exe_name.to_ascii_lowercase());
    !parent_alive
        && cmd.iter().any(|a| a.to_ascii_lowercase() == marker)
        && !cmd.iter().any(|a| a.starts_with("--type="))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    #[test]
    fn only_browser_processes_of_a_gone_neuron() {
        // Command lines seen on a stuck start (paths shortened).
        let browser = args(
            "msedgewebview2.exe --embedded-browser-webview=1 --webview-exe-name=neuron.exe \
             --webview-exe-version=0.2.12 --noerrdialogs",
        );
        let gpu = args("msedgewebview2.exe --type=gpu-process --webview-exe-name=neuron.exe --noerrdialogs");
        let other_app = args("msedgewebview2.exe --embedded-browser-webview=1 --webview-exe-name=Teams.exe");
        assert!(lingering_browser(&browser, "neuron.exe", false));
        assert!(lingering_browser(&browser, "Neuron.exe", false), "exe name case");
        assert!(!lingering_browser(&browser, "neuron.exe", true), "Neuron still running");
        assert!(!lingering_browser(&gpu, "neuron.exe", false), "child of the browser process");
        assert!(!lingering_browser(&other_app, "neuron.exe", false));
    }

    #[test]
    fn own_process_is_alive() {
        let mut system = System::new();
        assert!(process_alive(&mut system, std::process::id()));
    }
}
