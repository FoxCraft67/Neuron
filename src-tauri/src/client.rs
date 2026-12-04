//! The phone app's backend (mobile/): a device that only controls its paired hosts. No agents, no hosting: the
//! remote layer as a client ([`crate::remote::client_api`]), its SQLite (paired hosts, settings) and the files sent
//! to or fetched from the hosts. Built in every configuration, so that the desktop tests cover it too; its Tauri
//! commands are in the phone app's crate (mobile/src-tauri).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::db::Db;
use crate::error::AppResult;
use crate::events::EventSink;
use crate::remote::node::Backend;
use crate::remote::{ClientBackend, Remote, RemoteCtx, RemoteSettings};

/// State of the phone app, managed by Tauri.
pub struct MobileState {
    pub db: Db,
    pub remote: Remote,
    pub events: Arc<dyn EventSink>,
    pub data_dir: PathBuf,
}

/// Shared handle to [`MobileState`].
pub type MobileShared = Arc<MobileState>;

impl MobileState {
    /// Opens (creates) the database in the app's data folder (`app.path().app_data_dir()` on the phone).
    pub fn open(data_dir: PathBuf, events: Arc<dyn EventSink>) -> AppResult<MobileShared> {
        std::fs::create_dir_all(&data_dir)?;
        let db = Db::open(&data_dir.join("neuron.db"))?;
        // First launch: a phone moves between networks and Android limits mDNS, so its computers are found through
        // the address directory (internet mode); it has no host name to show either.
        db.blocking(|c| {
            if crate::remote::settings_saved(c)? {
                return Ok(());
            }
            let settings = RemoteSettings {
                internet: true,
                device_name: crate::tr!("Téléphone", "Phone"),
                ..RemoteSettings::default()
            };
            crate::remote::save_settings(c, &settings)
        })?;
        let remote = Remote::new(data_dir.clone());
        Ok(Arc::new(Self { db, remote, events, data_dir }))
    }
}

impl RemoteCtx for MobileState {
    fn db(&self) -> &Db {
        &self.db
    }

    fn events(&self) -> &dyn EventSink {
        self.events.as_ref()
    }

    fn remote(&self) -> &Remote {
        &self.remote
    }

    fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn backend(self: &Arc<Self>) -> Arc<dyn Backend> {
        Arc::new(ClientBackend::new(self))
    }

    fn can_host(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::HeadlessSink;
    use crate::remote::client_api;

    #[tokio::test]
    async fn phone_never_hosts() {
        let dir = std::env::temp_dir().join(format!("neuron-mobile-{}", uuid::Uuid::new_v4()));
        let state = MobileState::open(dir.clone(), Arc::new(HeadlessSink)).unwrap();
        // Even with `enabled` saved (settings copied from elsewhere), a phone accepts no device.
        client_api::update_settings(&state, |s| s.enabled = true).await.unwrap();
        let status = client_api::status(state.as_ref()).await.unwrap();
        assert!(!status.running, "nothing to control yet: no endpoint");
        assert!(status.settings.internet, "a phone reaches its computers through the address directory");
        assert!(client_api::devices(state.as_ref()).await.unwrap().hosts.is_empty());
        state.remote.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole path of the phone app, in one process: a desktop host (`AppState`) opens a pairing window, the
    /// phone (`MobileState`) pairs as a phone (Chat access), calls the host's commands and narrows its events.
    #[cfg(feature = "desktop")]
    #[tokio::test(flavor = "multi_thread")]
    async fn phone_pairs_with_a_desktop_host_and_calls_it() {
        use crate::db::remote::AccessLevel;
        use crate::remote::protocol::DeviceKind;
        use crate::state::{AppPaths, AppState};

        let root = std::env::temp_dir().join(format!("neuron-phone-e2e-{}", uuid::Uuid::new_v4()));
        let host_dir = root.join("host");
        let paths = AppPaths {
            db_path: host_dir.join("neuron.db"),
            neuron_home: host_dir.join(".neuron"),
            memory_file: host_dir.join(".neuron/memory.md"),
            data_dir: host_dir,
        };
        let host = Arc::new(AppState::open(paths, Arc::new(HeadlessSink), std::time::Instant::now()).unwrap());
        client_api::update_settings(&host, |s| s.enabled = true).await.unwrap();
        let host_node = host.remote.ensure(&host).await.unwrap();
        let code = host_node.open_pairing(crate::db::remote::AccessLevel::Chat).unwrap();
        let link = host_node.pairing_link().expect("pairing link while the window is open");

        let phone = MobileState::open(root.join("phone"), Arc::new(HeadlessSink)).unwrap();
        // Local network only: the test never reaches the public relays.
        client_api::set_internet(&phone, false).await.unwrap();
        let name = client_api::pair_invite(&phone, &link, DeviceKind::Phone).await.unwrap();
        assert_eq!(name, host_node.name());
        let host_id = host_node.id().to_string();
        assert!(code.code.len() == 6);

        // The host knows it as a phone, with the Chat level by default.
        let clients = client_api::devices(host.as_ref()).await.unwrap().clients;
        assert_eq!(clients.len(), 1);
        assert_eq!((clients[0].kind, clients[0].level), (DeviceKind::Phone, AccessLevel::Chat));

        // The phone calls the host's commands and narrows the events it receives.
        let threads = client_api::call(&phone, &host_id, "list_threads".into(), None).await.unwrap();
        assert_eq!(threads, serde_json::json!([]));
        let filter = serde_json::json!({ "mode": "summary", "focus": [] });
        client_api::call(&phone, &host_id, "subscribe_events".into(), Some(filter)).await.unwrap();
        // Full-level commands stay out of reach.
        assert!(client_api::call(&phone, &host_id, "delete_project".into(), None).await.is_err());

        phone.remote.shutdown().await;
        host.remote.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);
    }
}
