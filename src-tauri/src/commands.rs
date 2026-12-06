//! `#[tauri::command]` functions exposed to the UI.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::deps::{self, DepsState, DepsStatus};
use crate::link_parser::{self, ParseResult, ParsedLink};
use crate::queue::{self, QueueState};
use crate::settings::{self, DownloadOptions, Settings};

pub struct SettingsState(pub Mutex<Settings>);
pub struct StartupSignal(pub Option<PathBuf>);

pub fn signal_startup(dir: Option<&Path>, ready: bool) -> std::io::Result<()> {
    let Some(dir) = dir.filter(|path| path.is_absolute() && path.is_dir()) else {
        return Ok(());
    };
    let name = if ready { "ready" } else { "failed" };
    let mut file = std::fs::File::create_new(dir.join(name))?;
    writeln!(file, "{}", std::process::id())
}

#[tauri::command]
pub fn startup_status(state: State<'_, StartupSignal>, ready: bool) -> Result<(), String> {
    signal_startup(state.0.as_deref(), ready).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn parse_links(text: String) -> Result<ParseResult, String> {
    if text.len() > 4 * 1024 * 1024 {
        return Err("Paste at most 4 MiB of text at a time".into());
    }
    tokio::task::spawn_blocking(move || link_parser::parse_links(&text))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn start_batch(
    app: AppHandle,
    links: Vec<ParsedLink>,
    mut opts: DownloadOptions,
) -> Result<u64, String> {
    // The UI sends Original / Numbered; the "number with title" setting picks the numbered variant.
    let with_title = app
        .state::<SettingsState>()
        .0
        .lock()
        .unwrap()
        .number_with_title;
    opts.naming = opts.naming.with_title(with_title);
    queue::start(&app, links, opts).await
}

#[tauri::command]
pub fn cancel_batch(queue: State<'_, QueueState>) {
    queue.cancel();
}

#[tauri::command]
pub async fn retry_failed(app: AppHandle) -> Result<u64, String> {
    queue::retry_failed(&app).await
}

#[tauri::command]
pub fn resume_batch(queue: State<'_, QueueState>, out_dir: Option<PathBuf>) -> Result<(), String> {
    queue.resume(out_dir)
}

#[tauri::command]
pub fn is_running(queue: State<'_, QueueState>) -> bool {
    queue.is_running()
}

#[tauri::command]
pub fn get_settings(state: State<'_, SettingsState>) -> Settings {
    state.0.lock().unwrap().clone()
}

#[tauri::command]
pub fn save_settings(
    state: State<'_, SettingsState>,
    settings: Settings,
) -> Result<Settings, String> {
    let settings = settings.sanitized();
    let mut current = state.0.lock().unwrap();
    settings::save(&settings).map_err(|e| e.to_string())?;
    *current = settings.clone();
    Ok(settings)
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle, current: Option<PathBuf>) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file();
    if let Some(dir) = current.filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// Opens a folder in Explorer, or opens Explorer with a file selected.
#[tauri::command]
pub fn open_path(app: AppHandle, path: PathBuf) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("File or folder not found".into());
    }
    if path.is_file() {
        return app
            .opener()
            .reveal_item_in_dir(&path)
            .map_err(|e| e.to_string());
    }
    if !path.is_dir() && path == app.state::<SettingsState>().0.lock().unwrap().out_dir {
        std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    }
    if !path.is_dir() {
        return Err("File or folder not found".into());
    }
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_log_folder(app: AppHandle) -> Result<(), String> {
    let dir = settings::log_dir();
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    open_path(app, dir)
}

#[tauri::command]
pub fn deps_status(deps: State<'_, DepsState>) -> DepsStatus {
    deps.status()
}

/// `force = false`: set up missing tools (first launch / Retry).
/// `force = true`: Settings → "Update tools".
#[tauri::command]
pub async fn update_deps(app: AppHandle, force: bool) -> Result<DepsStatus, String> {
    let deps = app.state::<DepsState>();
    if force {
        if app.state::<QueueState>().is_running() {
            return Err("Wait until the downloads finish".into());
        }
        deps::update_all(&app, &deps)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        let auto = app
            .state::<SettingsState>()
            .0
            .lock()
            .unwrap()
            .auto_update_ytdlp;
        deps::ensure(&app, &deps, auto).await;
    }
    Ok(deps.status())
}

/// Confirmed "Stop and quit": kill every job, then exit.
#[tauri::command]
pub async fn quit_app(app: AppHandle) -> Result<(), String> {
    let queue = app.state::<QueueState>();
    queue.cancel();
    for _ in 0..100 {
        if !queue.is_running() {
            app.exit(0);
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err("Downloads are still stopping. Wait a moment and try closing again.".into())
}
