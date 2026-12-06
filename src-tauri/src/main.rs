// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod deps;
mod errors;
mod link_parser;
mod output;
mod queue;
mod runner;
mod settings;
mod ytdlp_args;

use std::sync::Mutex;

use tauri::{Emitter, Manager, WindowEvent};

use commands::{SettingsState, StartupSignal};
use deps::DepsState;
use queue::QueueState;

fn main() {
    let initial_settings = settings::load();
    let auto_update = initial_settings.auto_update_ytdlp;
    let startup = std::env::var_os("UNKI_STARTUP_DIR").map(std::path::PathBuf::from);
    std::env::remove_var("UNKI_STARTUP_DIR");

    let result = tauri::Builder::default()
        // Must be first: a second launch focuses the running window and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(QueueState::default())
        .manage(DepsState::default())
        .manage(SettingsState(Mutex::new(initial_settings)))
        .manage(StartupSignal(startup.clone()))
        .setup(move |app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let deps = handle.state::<DepsState>();
                deps::ensure(&handle, &deps, auto_update).await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.app_handle().state::<QueueState>().is_running() {
                    // The UI asks "Downloads are running. Stop and quit?" and calls `quit_app`.
                    api.prevent_close();
                    let _ = window.emit("app:close-requested", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::parse_links,
            commands::start_batch,
            commands::cancel_batch,
            commands::retry_failed,
            commands::resume_batch,
            commands::is_running,
            commands::get_settings,
            commands::save_settings,
            commands::pick_folder,
            commands::open_path,
            commands::open_log_folder,
            commands::deps_status,
            commands::update_deps,
            commands::quit_app,
            commands::startup_status,
        ])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        let _ = commands::signal_startup(startup.as_deref(), false);
        eprintln!("Could not initialize the desktop window: {error}");
        std::process::exit(1);
    }
}
