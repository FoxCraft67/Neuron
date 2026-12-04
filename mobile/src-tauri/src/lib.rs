//! Neuron for phones: a paired device that follows and drives the chats of the user's computers. No agent runs
//! here: everything goes through the remote layer of `neuron_lib` ([`neuron_lib::client`]) to the paired hosts.

mod commands;
mod notify;

use std::sync::Arc;

use neuron_lib::client::{MobileShared, MobileState};
use neuron_lib::events::EventSink;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("warn,neuron_lib=info,neuron_mobile_lib=info")
            }),
        )
        .try_init();

    #[cfg_attr(not(mobile), allow(unused_mut))]
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_apk_installer::init());
    #[cfg(mobile)]
    {
        builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    }
    builder
        .setup(|app| {
            neuron_lib::i18n::set(neuron_lib::i18n::detect());
            let data_dir = app.path().app_data_dir()?;
            let events: Arc<dyn EventSink> =
                Arc::new(notify::MobileSink::new(app.handle().clone()));
            let state: MobileShared = MobileState::open(data_dir, events)?;
            // Photos sent with a message and files fetched from the hosts are shown through the asset protocol.
            let attachments_dir = neuron_lib::attachments::root(&state.data_dir);
            std::fs::create_dir_all(&attachments_dir)?;
            app.asset_protocol_scope()
                .allow_directory(&attachments_dir, true)?;
            neuron_lib::remote::spawn_start(&state);
            app.manage(state);
            Ok(())
        })
        .on_window_event(notify::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::remote_status,
            commands::remote_set_internet,
            commands::remote_set_device_name,
            commands::remote_nearby,
            commands::remote_pair,
            commands::remote_pair_invite,
            commands::remote_devices,
            commands::remote_forget,
            commands::remote_call,
            commands::remote_upload_attachments,
            commands::remote_fetch_attachments,
            commands::paste_attachment,
            commands::list_threads,
            commands::list_projects,
            commands::running_threads,
            commands::reconnect,
            commands::check_update,
            commands::install_update,
            commands::can_install_updates,
            commands::open_install_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Neuron");
}
