//! The desktop app: windows, tray, commands (feature `desktop`).

use std::sync::Arc;
use std::time::Instant;

use tauri::{Manager, RunEvent};
use tracing_subscriber::EnvFilter;

use crate::events::{EventSink, TauriSink};
use crate::state::{AppPaths, AppState, Shared};
use crate::{
    app_settings, attachments, background, clipboard, commands, control, desktop, diagnostics, env_path, i18n, launch,
    notifications, state, update, webkit,
};

pub fn run() {
    let started = Instant::now();
    // Relaunched by the watchdog: the stuck instance still holds the log file and the single instance lock.
    launch::wait_for_stuck_instance();
    init_tracing();
    diagnostics::install_panic_hook();
    log_environment();
    // A start stuck before `setup` relaunches itself instead of swallowing every later launch.
    launch::start_watchdog();
    launch::wait_for_previous();

    let isolated_dev = state::isolated_dev();
    let mut context = tauri::generate_context!();
    if isolated_dev {
        // Created in `setup` instead, with their own webview data (the installed app's stays untouched).
        for window in &mut context.config_mut().app.windows {
            window.create = false;
        }
    }

    let mut builder = tauri::Builder::default();
    if !isolated_dev {
        // First: a second launch (shortcut, autostart while running) just brings the window back.
        // `neuron --quick` (bound to a desktop shortcut, Wayland) opens the quick prompt of the running instance.
        // An isolated dev build skips it so that it can run next to the installed Neuron; the control channel still
        // locks its data folder.
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.iter().any(|a| a == desktop::QUICK_ARG) {
                desktop::toggle_quick(app);
            } else {
                desktop::show_main(app);
            }
        }));
    }
    let app = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![desktop::BACKGROUND_ARG]),
        ))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            launch::setup_reached();
            // CLIs installed since the session started (or in the installers' folders) are found right away.
            env_path::probe_login_shell();
            env_path::refresh_path();
            let paths = AppPaths::resolve()?;
            std::fs::create_dir_all(&paths.data_dir)?;
            diagnostics::begin_session(&paths.data_dir);
            if isolated_dev {
                create_isolated_windows(app, &paths.data_dir)?;
            }
            // `neuron serve` running on the same data (server mode, before the app was opened): it stops, the app
            // takes over its chats and endpoint.
            tauri::async_runtime::block_on(control::take_over(&paths.data_dir));
            let events: Arc<dyn EventSink> = Arc::new(TauriSink(app.handle().clone()));
            let state: Shared = Arc::new(AppState::open(paths, events, started)?);
            tracing::info!(
                setup_ms = state.setup_ms,
                db_open_us = state.db_open_us,
                db = %state.paths.db_path.display(),
                "neuron ready"
            );
            // Thumbnails of attachments are served through the asset protocol, limited to their folder.
            let attachments_dir = attachments::root(&state.paths.data_dir);
            if let Err(err) = std::fs::create_dir_all(&attachments_dir).map_err(|e| e.to_string()).and_then(|()| {
                app.asset_protocol_scope().allow_directory(&attachments_dir, true).map_err(|e| e.to_string())
            }) {
                tracing::warn!(%err, "attachments folder not served");
            }
            // The user's wallpaper (glass theme), same protocol, limited to its folder.
            let wallpapers_dir = app_settings::wallpapers_dir(&state.paths.data_dir);
            if let Err(err) = std::fs::create_dir_all(&wallpapers_dir).map_err(|e| e.to_string()).and_then(|()| {
                app.asset_protocol_scope().allow_directory(&wallpapers_dir, true).map_err(|e| e.to_string())
            }) {
                tracing::warn!(%err, "wallpapers folder not served");
            }
            // The identity (name + icon in the registry) belongs to the installed app.
            if !isolated_dev {
                let handle = app.handle().clone();
                let data_dir = state.paths.data_dir.clone();
                std::thread::spawn(move || notifications::register(&handle, &data_dir));
            }
            let mut settings =
                tauri::async_runtime::block_on(state.db.call(|c| app_settings::load(c))).unwrap_or_default();
            // First launch: language chosen in the installer, else the system's; then it is a normal setting.
            if settings.language.is_none() {
                settings.language = Some(i18n::detect());
                let to_save = settings.clone();
                if let Err(err) = tauri::async_runtime::block_on(state.db.call(move |c| app_settings::save(c, to_save)))
                {
                    tracing::warn!(%err, "language not saved");
                }
            }
            i18n::set(settings.language.unwrap_or(i18n::Language::En));
            app.manage(Arc::clone(&state));
            // Tray, global shortcut, start with Windows; shows the main window unless started in the background.
            desktop::setup(app.handle(), &settings);
            background::start(&state);
            // Only here, not in `neuron serve`: a version is announced once, to the app that can show it.
            update::spawn_periodic(&state);
            crate::agents::cli_updates::spawn_periodic(&state);
            spawn_control(app.handle(), &state);
            Ok(())
        })
        .on_window_event(desktop::on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::system::open_folder,
            commands::system::open_link,
            commands::system::app_info,
            commands::system::frontend_log,
            commands::system::send_notification,
            commands::system::show_thread,
            commands::system::show_new_chat,
            commands::system::webview_info,
            commands::system::take_crash_marker,
            clipboard::clipboard_paste,
            commands::dashboard::dashboard_snapshot,
            commands::dashboard::usage_report,
            commands::dashboard::refresh_quotas,
            commands::dashboard::update_provider,
            commands::dashboard::list_projects,
            commands::dashboard::list_threads,
            commands::dashboard::get_thread,
            commands::threads::create_thread,
            commands::groups::create_group_chat,
            commands::groups::continue_group,
            commands::groups::set_group_turns,
            commands::groups::get_group_work,
            commands::threads::send_message,
            commands::threads::import_attachments,
            commands::threads::list_slash_commands,
            commands::threads::agent_images,
            commands::threads::paste_attachment,
            commands::threads::respond_permission,
            commands::threads::stop_thread,
            commands::threads::get_thread_history,
            commands::threads::get_thread_subagents,
            commands::threads::rename_thread,
            commands::threads::delete_thread,
            commands::threads::restore_thread,
            commands::threads::set_thread_pinned,
            commands::threads::set_thread_archived,
            commands::threads::move_thread,
            commands::threads::search_messages,
            commands::threads::running_threads,
            commands::threads::prompt_history,
            commands::threads::default_cwd,
            commands::threads::update_thread_settings,
            commands::threads::list_models,
            commands::access::agent_access,
            commands::access::check_agent_access,
            commands::access::install_agent,
            commands::access::login_agent,
            commands::access::cli_updates,
            commands::access::update_cli,
            commands::extensions::list_agent_extensions,
            commands::extensions::read_skill_file,
            commands::extensions::open_extension_path,
            commands::extensions::add_mcp_server,
            commands::extensions::remove_mcp_server,
            commands::extensions::set_mcp_enabled,
            commands::extensions::check_mcp_health,
            commands::extensions::create_skill,
            commands::extensions::delete_skill,
            commands::extensions::set_plugin_enabled,
            commands::extensions::uninstall_plugin,
            commands::extensions::search_plugin_catalog,
            commands::extensions::plugin_details,
            commands::extensions::install_plugin,
            commands::extensions::update_plugin,
            commands::extensions::list_plugin_marketplaces,
            commands::extensions::add_plugin_marketplace,
            commands::extensions::remove_plugin_marketplace,
            commands::extensions::update_plugin_marketplaces,
            commands::extensions::import_claude_plugins_into_antigravity,
            commands::projects::project_context,
            commands::projects::save_project_context,
            commands::projects::project_overview,
            commands::projects::thread_context,
            commands::projects::list_directory,
            commands::projects::create_project_folder,
            commands::projects::rename_project,
            commands::settings::get_app_settings,
            commands::settings::update_app_settings,
            commands::settings::window_backdrop,
            commands::settings::import_wallpaper,
            commands::settings::test_generic_cli,
            commands::pricing::pricing_status,
            commands::pricing::refresh_prices,
            commands::memory::list_memories,
            commands::memory::create_memory,
            commands::memory::update_memory,
            commands::memory::delete_memory,
            commands::memory::search_memories,
            commands::memory::memory_info,
            commands::memory::open_memory_file,
            commands::memory::memory_import_sources,
            commands::memory::read_memory_import_file,
            commands::memory::split_memory_import,
            commands::memory::reformulate_memory_import,
            commands::memory::import_memories,
            commands::memory::antigravity_mcp_status,
            commands::memory::connect_antigravity_mcp,
            commands::memory::disconnect_antigravity_mcp,
            commands::threads::create_project,
            commands::threads::delete_project,
            commands::remote::remote_status,
            commands::remote::remote_set_enabled,
            commands::remote::remote_set_device_name,
            commands::remote::remote_set_internet,
            commands::remote::remote_start_pairing,
            commands::remote::remote_cancel_pairing,
            commands::remote::remote_nearby,
            commands::remote::remote_stop_scanning,
            commands::remote::remote_pair,
            commands::remote::remote_pair_invite,
            commands::remote::remote_devices,
            commands::remote::remote_set_level,
            commands::remote::remote_set_tools,
            commands::remote::remote_list_grants,
            commands::remote::remote_create_grant,
            commands::remote::remote_bind_grant_thread,
            commands::remote::remote_revoke_grant,
            commands::remote::remote_revoke_grants_for_thread,
            commands::remote::remote_host_capabilities,
            commands::remote::remote_revoke,
            commands::remote::remote_forget,
            commands::remote::remote_call,
            commands::remote::remote_upload_attachments,
            commands::remote::remote_fetch_attachments,
            commands::update::update_status,
            commands::update::update_check,
            commands::update::update_install,
            commands::update::take_update_result,
        ])
        .build(context)
        .expect("error while building Neuron");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // Never leave orphan agent processes behind.
            if let Some(state) = handle.try_state::<Shared>() {
                control::cleanup(&state.paths.data_dir);
                diagnostics::end_session(&state.paths.data_dir);
                state.agents.shutdown_all();
                // Tell the connected devices we are leaving (bounded: never hold the exit).
                let remote = state.remote.clone();
                tauri::async_runtime::block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), remote.shutdown()).await;
                });
            }
        }
    });
}

/// The `neuron` command line talks to this instance through the control channel (also the instance lock).
/// Isolated dev build: the windows of `tauri.conf.json`, with their webview data (local storage, cache) in
/// `<data_dir>/webview` instead of the installed app's folder, and « (dev) » in their title.
fn create_isolated_windows(app: &tauri::App, data_dir: &std::path::Path) -> tauri::Result<()> {
    let webview_dir = data_dir.join("webview");
    std::fs::create_dir_all(&webview_dir)?;
    for config in &app.config().app.windows {
        tauri::WebviewWindowBuilder::from_config(app.handle(), config)?
            .title(format!("{} (dev)", config.title))
            .data_directory(webview_dir.clone())
            .build()?;
    }
    Ok(())
}

fn spawn_control(app: &tauri::AppHandle, state: &Shared) {
    let handle = app.clone();
    let ctl = control::Control {
        state: Arc::clone(state),
        mode: control::InstanceMode::App,
        on_shutdown: Box::new(move || handle.exit(0)),
    };
    let data_dir = state.paths.data_dir.clone();
    tauri::async_runtime::spawn(async move {
        match control::bind(&data_dir).await {
            Ok(listener) => control::spawn(listener, ctl),
            Err(err) => tracing::warn!(%err, "control channel not available"),
        }
    });
}

fn init_tracing() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,neuron_lib=info,frontend=info"));
    // Also in `<data_dir>/logs/neuron.log`: what led to a crash stays readable after it.
    let file = AppPaths::resolve()
        .ok()
        .and_then(|p| diagnostics::open_log(&p.data_dir))
        .map(|file| tracing_subscriber::fmt::layer().with_ansi(false).with_writer(std::sync::Mutex::new(file)));
    // `try_init` so tests or re-entrant calls never panic.
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .with(file)
        .try_init();
}

/// One line describing the environment, at the top of the log (the usual suspects of display bugs and crashes).
fn log_environment() {
    let webview = webkit::runtime_version();
    #[cfg(target_os = "linux")]
    {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            webkitgtk = webview.as_deref().unwrap_or("?"),
            session = %var("XDG_SESSION_TYPE"),
            desktop = %var("XDG_CURRENT_DESKTOP"),
            gpu = ?env_path::gpu_drivers(),
            dmabuf_renderer_disabled = std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_some(),
            paste_guard = webkit::paste_guard_enabled(),
            "neuron starting"
        );
        if let Some(warning) = webview.as_deref().and_then(|v| webkit::crash_warning(v, None)) {
            tracing::warn!("{warning}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    tracing::info!(version = env!("CARGO_PKG_VERSION"), webview = webview.as_deref().unwrap_or("?"), "neuron starting");
}
