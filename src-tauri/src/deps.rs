//! Helper tools: find, download, verify and update yt-dlp, ffmpeg and deno.
//!
//! Managed tools are published as immutable, verified generations. Absolute
//! system PATH entries are an explicit trust boundary for manually installed tools.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::runner;
use crate::settings;
use crate::ytdlp_args::ToolPaths;

const USER_AGENT: &str = concat!("UnkiMediaDownloader/", env!("CARGO_PKG_VERSION"));
const UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Ytdlp,
    Ffmpeg,
    Deno,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::Ytdlp, Tool::Ffmpeg, Tool::Deno];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Ytdlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Deno => "deno",
        }
    }

    /// Executable base name, without extension.
    fn bin_name(self) -> &'static str {
        match self {
            Tool::Ytdlp => "yt-dlp",
            Tool::Ffmpeg => "ffmpeg",
            Tool::Deno => "deno",
        }
    }

    fn repo(self) -> &'static str {
        match self {
            Tool::Ytdlp => "yt-dlp/yt-dlp",
            Tool::Ffmpeg => "yt-dlp/FFmpeg-Builds",
            Tool::Deno => "denoland/deno",
        }
    }

    /// Release asset for this OS, or `None` when it must come from the system.
    fn asset(self) -> Option<&'static str> {
        let windows = cfg!(windows);
        let mac = cfg!(target_os = "macos");
        let arm = cfg!(target_arch = "aarch64");
        Some(match self {
            Tool::Ytdlp if windows => "yt-dlp.exe",
            Tool::Ytdlp if mac => "yt-dlp_macos",
            Tool::Ytdlp if arm => "yt-dlp_linux_aarch64",
            Tool::Ytdlp => "yt-dlp_linux",
            Tool::Ffmpeg if windows => "ffmpeg-master-latest-win64-gpl.zip",
            Tool::Ffmpeg => return None,
            Tool::Deno if windows => "deno-x86_64-pc-windows-msvc.zip",
            Tool::Deno if mac && arm => "deno-aarch64-apple-darwin.zip",
            Tool::Deno if mac => "deno-x86_64-apple-darwin.zip",
            Tool::Deno if arm => "deno-aarch64-unknown-linux-gnu.zip",
            Tool::Deno => "deno-x86_64-unknown-linux-gnu.zip",
        })
    }

    fn executables(self) -> Vec<String> {
        let mut names = vec![exe_name(self.bin_name())];
        if self == Self::Ffmpeg {
            names.push(exe_name("ffprobe"));
        }
        names
    }
}

pub fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Appdata,
    Path,
    Missing,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolInfo {
    pub tool: Tool,
    pub name: &'static str,
    pub version: Option<String>,
    pub source: Source,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DepsStatus {
    pub ready: bool,
    pub busy: bool,
    /// i18n key of a setup problem (`offline`, `ffmpeg_missing`, ...).
    pub error: Option<String>,
    pub error_detail: Option<String>,
    pub tools: Vec<ToolInfo>,
}

#[derive(Debug, Clone, Serialize)]
struct DepsProgress {
    tool: Tool,
    name: &'static str,
    percent: Option<f64>,
    /// checking | downloading | verifying | extracting | ready | updating | error
    state: &'static str,
}

/// Persisted in `deps.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct DepsFile {
    last_ytdlp_check: u64,
}

pub struct DepsState {
    status: RwLock<DepsStatus>,
    /// Serializes setup and updates so two jobs never update yt-dlp at once.
    lock: tokio::sync::Mutex<()>,
}

impl Default for DepsState {
    fn default() -> Self {
        DepsState {
            status: RwLock::new(DepsStatus {
                ready: false,
                busy: true,
                error: None,
                error_detail: None,
                tools: Vec::new(),
            }),
            lock: tokio::sync::Mutex::new(()),
        }
    }
}

impl DepsState {
    pub fn status(&self) -> DepsStatus {
        self.status.read().unwrap().clone()
    }

    pub fn tool_paths(&self) -> Option<ToolPaths> {
        let st = self.status.read().unwrap();
        if !st.ready {
            return None;
        }
        let path = |t: Tool| {
            st.tools
                .iter()
                .find(|i| i.tool == t)
                .and_then(|i| i.path.clone())
        };
        let ffmpeg = path(Tool::Ffmpeg)?;
        Some(ToolPaths {
            ytdlp: path(Tool::Ytdlp)?,
            ffmpeg_location: ffmpeg.parent().map(Path::to_path_buf).unwrap_or(ffmpeg),
            deno: path(Tool::Deno),
        })
    }

    fn set(&self, f: impl FnOnce(&mut DepsStatus)) {
        f(&mut self.status.write().unwrap());
    }
}

pub fn bin_dir() -> PathBuf {
    settings::local_data_dir().join("bin")
}

fn deps_file_path() -> PathBuf {
    settings::local_data_dir().join("deps.json")
}

fn load_deps_file() -> DepsFile {
    std::fs::read(deps_file_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_deps_file(f: &DepsFile) {
    let p = deps_file_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let (Some(dir), Ok(json)) = (p.parent(), serde_json::to_vec(f)) {
        if let Ok(mut file) = tempfile::NamedTempFile::new_in(dir) {
            if file.write_all(&json).is_ok() {
                let _ = file.persist(p);
            }
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tool_dir(tool: Tool) -> PathBuf {
    bin_dir().join("verified-v1").join(tool.label())
}

fn regular(path: &Path, directory: bool) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        }
    })
}

fn file_digest(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        hasher.update(&buffer[..size]);
    }
    Ok(hex(&hasher.finalize()))
}

fn verified_generation(tool: Tool, dir: &Path) -> bool {
    let manifest = dir.join("verified.json");
    if !regular(dir, true) || !regular(&manifest, false) {
        return false;
    }
    let Ok(file) = std::fs::File::open(manifest) else {
        return false;
    };
    let Ok(hashes) = serde_json::from_reader::<_, HashMap<String, String>>(file.take(4096)) else {
        return false;
    };
    tool.executables().iter().all(|name| {
        let path = dir.join(name);
        regular(&path, false)
            && hashes
                .get(name)
                .is_some_and(|expected| file_digest(&path).is_ok_and(|actual| actual == *expected))
    })
}

/// Best-effort cleanup of `tool`'s folder: interrupted `.staging-*` downloads and
/// superseded generations are removed. The selected generation (the one holding
/// `selected`) and the newest other verified generation are kept, because jobs
/// that started before an update may still be running from it. Failures (for
/// example an executable that is still running on Windows) are ignored and
/// retried on the next start.
fn prune_generations(tool: Tool, selected: &Path) {
    prune_root(tool, &tool_dir(tool), selected);
}

fn prune_root(tool: Tool, root: &Path, selected: &Path) {
    let keep = selected.parent();
    let mut generations = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if !regular(&path, true) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".staging-") {
            let _ = std::fs::remove_dir_all(&path);
        } else if name.starts_with("version-") {
            generations.push(path);
        }
    }
    generations.sort_unstable();
    let previous = generations
        .iter()
        .rev()
        .find(|dir| Some(dir.as_path()) != keep && verified_generation(tool, dir))
        .cloned();
    for dir in generations {
        if Some(dir.as_path()) != keep && Some(&dir) != previous.as_ref() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

async fn locate(tool: Tool) -> Option<(Source, PathBuf, String)> {
    let mut dirs = tokio::task::spawn_blocking(move || {
        let mut entries: Vec<_> = std::fs::read_dir(tool_dir(tool))
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("version-"))
            .map(|entry| entry.path())
            .collect();
        entries.sort_unstable();
        entries
    })
    .await
    .unwrap_or_default();
    let name = exe_name(tool.bin_name());
    while let Some(dir) = dirs.pop() {
        let path = dir.join(&name);
        if tokio::task::spawn_blocking(move || verified_generation(tool, &dir))
            .await
            .unwrap_or(false)
        {
            if let Some(version) = probe(tool, &path).await {
                return Some((Source::Appdata, path, version));
            }
        }
    }

    let paths = std::env::var_os("PATH")?;
    let managed = settings::local_data_dir().canonicalize().ok();
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent()?.canonicalize().ok());
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    for dir in std::env::split_paths(&paths).filter(|dir| dir.is_absolute()) {
        let Ok(path) = dir.join(&name).canonicalize() else {
            continue;
        };
        if [&managed, &app_dir, &cwd]
            .into_iter()
            .flatten()
            .any(|root| path.starts_with(root))
        {
            continue;
        }
        if let Some(version) = probe(tool, &path).await {
            return Some((Source::Path, path, version));
        }
    }
    None
}

async fn probe(tool: Tool, path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let version = detect_version(tool, path).await?;
    if tool == Tool::Ffmpeg {
        let ffprobe = path.with_file_name(exe_name("ffprobe"));
        if !ffprobe.is_file() {
            return None;
        }
        let args = [OsString::from("-version")];
        let cancel = tokio_util::sync::CancellationToken::new();
        let (ok, out, _) = runner::capture(&ffprobe, &args, &cancel, Duration::from_secs(20)).await;
        if !ok || !out.starts_with("ffprobe version ") {
            return None;
        }
    }
    Some(version)
}

/// Ask a tool for its version.
async fn detect_version(tool: Tool, path: &Path) -> Option<String> {
    let arg = match tool {
        Tool::Ffmpeg => "-version",
        _ => "--version",
    };
    let mut args = Vec::new();
    if tool == Tool::Ytdlp {
        args.extend(
            crate::ytdlp_args::ISOLATION_ARGS
                .iter()
                .copied()
                .map(OsString::from),
        );
    }
    args.push(OsString::from(arg));
    let cancel = tokio_util::sync::CancellationToken::new();
    let (ok, out, _) = runner::capture(path, &args, &cancel, Duration::from_secs(20)).await;
    if !ok {
        return None;
    }
    let first = out.lines().next()?.trim().to_string();
    match tool {
        Tool::Ytdlp if first.starts_with(|ch: char| ch.is_ascii_digit()) => Some(first),
        Tool::Ffmpeg => first
            .strip_prefix("ffmpeg version ")?
            .split_whitespace()
            .next()
            .map(str::to_owned),
        Tool::Deno => first
            .strip_prefix("deno ")?
            .split_whitespace()
            .next()
            .map(str::to_owned),
        _ => None,
    }
}

fn emit_progress(app: &AppHandle, tool: Tool, percent: Option<f64>, state: &'static str) {
    let _ = app.emit(
        "deps:progress",
        DepsProgress {
            tool,
            name: tool.label(),
            percent,
            state,
        },
    );
}

fn emit_status(app: &AppHandle, deps: &DepsState) {
    let _ = app.emit("deps:status", deps.status());
}

/// Startup: find every tool, download what is missing, then (once per 24 h) check for a newer yt-dlp.
pub async fn ensure(app: &AppHandle, deps: &DepsState, auto_update: bool) {
    let _guard = deps.lock.lock().await;
    deps.set(|s| {
        s.busy = true;
        s.error = None;
        s.error_detail = None;
    });
    emit_status(app, deps);
    let file = load_deps_file();
    let mut infos = Vec::new();
    let mut error: Option<(String, String)> = None;

    for tool in Tool::ALL {
        emit_progress(app, tool, None, "checking");
        let (source, path, version) = match locate(tool).await {
            Some((source, path, version)) => (source, Some(path), Some(version)),
            None => match install(app, tool).await {
                Ok((path, version)) => (Source::Appdata, Some(path), Some(version)),
                Err(e) => {
                    emit_progress(app, tool, None, "error");
                    if error.is_none() {
                        let key = if tool.asset().is_none() {
                            "tool_missing_system"
                        } else {
                            e.key()
                        };
                        error = Some((key.to_string(), format!("{}: {}", tool.label(), e)));
                    }
                    (Source::Missing, None, None)
                }
            },
        };
        if let (Source::Appdata, Some(path)) = (source, &path) {
            prune_generations(tool, path);
        }
        if path.is_some() {
            emit_progress(app, tool, Some(100.0), "ready");
        }
        infos.push(ToolInfo {
            tool,
            name: tool.label(),
            version,
            source,
            path,
        });
    }
    let ready = infos.iter().all(|i| i.path.is_some());
    deps.set(|s| {
        s.tools = infos;
        s.ready = ready;
        s.busy = false;
        s.error = error.as_ref().map(|e| e.0.clone());
        s.error_detail = error.map(|e| e.1);
    });
    emit_status(app, deps);
    drop(_guard);

    if ready
        && auto_update
        && now_secs().saturating_sub(file.last_ytdlp_check) > UPDATE_INTERVAL_SECS
    {
        if let Err(error) = update_ytdlp(app, deps).await {
            deps.set(|status| {
                status.error = Some(error.key().to_owned());
                status.error_detail = Some(format!(
                    "yt-dlp update: {error}; keeping the verified version"
                ));
            });
            emit_status(app, deps);
        }
    }
}

/// Check GitHub for a newer yt-dlp without modifying binaries used by running jobs.
pub async fn update_ytdlp(app: &AppHandle, deps: &DepsState) -> Result<bool, DepsError> {
    let _guard = deps.lock.lock().await;
    let info = deps
        .status()
        .tools
        .into_iter()
        .find(|t| t.tool == Tool::Ytdlp);
    let Some(info) = info else { return Ok(false) };
    if info.source != Source::Appdata {
        // Managed by the system's package manager.
        return Ok(false);
    }

    let mut file = load_deps_file();
    file.last_ytdlp_check = now_secs();
    save_deps_file(&file);

    let release = latest_release(Tool::Ytdlp).await?;
    let latest = release.tag_name.trim_start_matches('v').to_string();
    if info.version.as_deref() == Some(latest.as_str()) {
        return Ok(false);
    }

    replace_tool(app, deps, Tool::Ytdlp, &release).await?;
    emit_status(app, deps);
    Ok(true)
}

/// Download, verify and publish a new generation of `tool`, then switch the
/// shared status to it. Jobs that already started keep their previous generation.
/// On failure the verified generation in use stays active and the UI progress
/// indicator is reset instead of staying on "updating".
async fn replace_tool(
    app: &AppHandle,
    deps: &DepsState,
    tool: Tool,
    release: &Release,
) -> Result<(), DepsError> {
    emit_progress(app, tool, Some(0.0), "updating");
    match download_and_place(app, tool, release).await {
        Ok((path, version)) => {
            prune_generations(tool, &path);
            deps.set(|s| {
                if let Some(t) = s.tools.iter_mut().find(|t| t.tool == tool) {
                    t.version = Some(version);
                    t.path = Some(path);
                }
            });
            emit_progress(app, tool, Some(100.0), "ready");
            Ok(())
        }
        Err(error) => {
            emit_progress(app, tool, None, "error");
            Err(error)
        }
    }
}

/// Settings → "Update tools": update yt-dlp, and re-download ffmpeg / deno that live in app data.
pub async fn update_all(app: &AppHandle, deps: &DepsState) -> Result<(), DepsError> {
    update_ytdlp(app, deps).await?;
    let _guard = deps.lock.lock().await;
    let mut result = Ok(());
    for tool in [Tool::Ffmpeg, Tool::Deno] {
        let info = deps.status().tools.into_iter().find(|t| t.tool == tool);
        let Some(info) = info else { continue };
        if info.source != Source::Appdata || tool.asset().is_none() {
            continue;
        }
        let release = match latest_release(tool).await {
            Ok(release) => release,
            Err(error) => {
                result = Err(error);
                break;
            }
        };
        if tool == Tool::Deno
            && info.version.as_deref() == Some(release.tag_name.trim_start_matches('v'))
        {
            continue;
        }
        if let Err(error) = replace_tool(app, deps, tool, &release).await {
            result = Err(error);
            break;
        }
    }
    emit_status(app, deps);
    result
}

async fn install(app: &AppHandle, tool: Tool) -> Result<(PathBuf, String), DepsError> {
    if tool.asset().is_none() {
        return Err(DepsError::Unsupported);
    }
    emit_progress(app, tool, Some(0.0), "downloading");
    let release = latest_release(tool).await?;
    download_and_place(app, tool, &release).await
}

// ---------------------------------------------------------------------------
// GitHub + download
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum DepsError {
    Offline(String),
    Http(String),
    Checksum(String),
    Io(String),
    Unsupported,
}

impl DepsError {
    pub fn key(&self) -> &'static str {
        match self {
            DepsError::Offline(_) => "offline",
            DepsError::Http(_) => "download_failed",
            DepsError::Checksum(_) => "checksum",
            DepsError::Io(_) => "disk",
            DepsError::Unsupported => "tool_missing_system",
        }
    }
}

impl std::fmt::Display for DepsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DepsError::Offline(e) => write!(f, "no internet connection ({e})"),
            DepsError::Http(e) => write!(f, "download failed ({e})"),
            DepsError::Checksum(detail) => {
                write!(f, "tool integrity verification failed: {detail}")
            }
            DepsError::Io(e) => write!(f, "could not write the file ({e})"),
            DepsError::Unsupported => write!(
                f,
                "not available for download on this system; please install it"
            ),
        }
    }
}

impl From<reqwest::Error> for DepsError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_connect() || e.is_timeout() {
            DepsError::Offline(e.without_url().to_string())
        } else {
            DepsError::Http(e.without_url().to_string())
        }
    }
}

impl From<std::io::Error> for DepsError {
    fn from(e: std::io::Error) -> Self {
        DepsError::Io(e.to_string())
    }
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn client() -> Result<reqwest::Client, DepsError> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || !allowed_download_url(attempt.url()) {
                attempt.error("unexpected release download redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| DepsError::Http(e.to_string()))
}

async fn latest_release(tool: Tool) -> Result<Release, DepsError> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        tool.repo()
    );
    let resp = client()?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(DepsError::Http(format!(
            "GitHub answered {}",
            resp.status()
        )));
    }
    Ok(resp.json::<Release>().await?)
}

fn allowed_download_url(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

fn exact_asset<'a>(release: &'a Release, name: &str) -> Result<(&'a Asset, &'a str), DepsError> {
    let mut matching = release.assets.iter().filter(|asset| asset.name == name);
    let asset = matching
        .next()
        .ok_or_else(|| DepsError::Http(format!("{name} is missing from the latest release")))?;
    if matching.next().is_some() {
        return Err(DepsError::Checksum(format!(
            "duplicate release asset: {name}"
        )));
    }
    let expected = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| {
            DepsError::Checksum(format!(
                "GitHub did not provide a valid SHA-256 digest for {name}"
            ))
        })?;
    Ok((asset, expected))
}

/// The download URL must be this tool's own GitHub release asset, by exact name.
fn asset_url(tool: Tool, asset: &Asset, asset_name: &str) -> Result<url::Url, DepsError> {
    let url = url::Url::parse(&asset.browser_download_url)
        .map_err(|_| DepsError::Http("invalid release asset URL".into()))?;
    if !allowed_download_url(&url)
        || url.host_str() != Some("github.com")
        || !url
            .path()
            .starts_with(&format!("/{}/releases/download/", tool.repo()))
        || url.path_segments().and_then(Iterator::last) != Some(asset_name)
    {
        return Err(DepsError::Http(
            "unexpected release asset origin or name".into(),
        ));
    }
    Ok(url)
}

async fn download_and_place(
    app: &AppHandle,
    tool: Tool,
    release: &Release,
) -> Result<(PathBuf, String), DepsError> {
    let asset_name = tool.asset().ok_or(DepsError::Unsupported)?;
    let (asset, expected) = exact_asset(release, asset_name)?;
    let url = asset_url(tool, asset, asset_name)?;
    let root = tool_dir(tool);
    tokio::fs::create_dir_all(&root).await?;
    let stage = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(&root)?;
    let tmp = stage.path().join("download");
    let actual = stream_to_file(app, tool, url, &tmp).await?;
    emit_progress(app, tool, Some(100.0), "verifying");
    if !expected.eq_ignore_ascii_case(&actual) {
        return Err(DepsError::Checksum(format!(
            "SHA-256 mismatch for {asset_name}"
        )));
    }

    let name = exe_name(tool.bin_name());
    let executable = stage.path().join(&name);
    let wanted = tool.executables();
    if asset_name.ends_with(".zip") {
        emit_progress(app, tool, None, "extracting");
        let zip_path = tmp.clone();
        let out_dir = stage.path().to_path_buf();
        let names = wanted.clone();
        tokio::task::spawn_blocking(move || extract_zip(&zip_path, &out_dir, &names))
            .await
            .map_err(|e| DepsError::Io(e.to_string()))??;
        tokio::fs::remove_file(&tmp).await?;
    } else {
        tokio::fs::rename(&tmp, &executable).await?;
    }

    let folder = stage.path().to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<(), DepsError> {
        let mut hashes = HashMap::new();
        for name in wanted {
            let path = folder.join(&name);
            make_executable(&path)?;
            hashes.insert(name, file_digest(&path)?);
        }
        let stamp = std::fs::File::create_new(folder.join("verified.json"))?;
        serde_json::to_writer(&stamp, &hashes).map_err(|e| DepsError::Io(e.to_string()))?;
        stamp.sync_all()?;
        Ok(())
    })
    .await
    .map_err(|e| DepsError::Io(e.to_string()))??;

    let version = probe(tool, &executable).await.ok_or_else(|| {
        DepsError::Io(format!(
            "verified {asset_name} could not run on this computer"
        ))
    })?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let suffix = stage
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let destination = root.join(format!("version-{nanos:039}-{suffix}"));
    tokio::fs::rename(stage.path(), &destination).await?;
    Ok((destination.join(name), version))
}

/// Stream a URL to `dest`, emitting progress, and return the SHA-256 hex digest.
async fn stream_to_file(
    app: &AppHandle,
    tool: Tool,
    url: url::Url,
    dest: &Path,
) -> Result<String, DepsError> {
    let resp = client()?.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(DepsError::Http(format!(
            "server answered {}",
            resp.status()
        )));
    }
    let total = resp.content_length();
    if total.is_some_and(|size| size > MAX_ASSET_BYTES) {
        return Err(DepsError::Http(
            "release asset exceeds the size limit".into(),
        ));
    }
    let mut file = tokio::fs::File::create_new(dest).await?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut last = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        done += chunk.len() as u64;
        if done > MAX_ASSET_BYTES {
            return Err(DepsError::Http(
                "release asset exceeds the size limit".into(),
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        if last.elapsed() >= Duration::from_millis(150) {
            last = Instant::now();
            let pct = total
                .filter(|t| *t > 0)
                .map(|t| (done as f64 / t as f64 * 100.0).min(100.0));
            emit_progress(app, tool, pct, "downloading");
        }
    }
    file.sync_all().await?;
    drop(file);
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn extract_zip(zip_path: &Path, out_dir: &Path, wanted: &[String]) -> Result<(), DepsError> {
    let f = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| DepsError::Io(e.to_string()))?;
    let mut found = std::collections::HashSet::new();
    let mut remaining = MAX_ASSET_BYTES;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| DepsError::Io(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_string();
        if !wanted.contains(&name) {
            continue;
        }
        if entry.enclosed_name().is_none()
            || entry.name().contains(['\\', ':'])
            || entry
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
            || !found.insert(name.clone())
            || entry.size() == 0
            || entry.size() > remaining
        {
            return Err(DepsError::Io(format!("invalid archive entry for {name}")));
        }
        let expected_size = entry.size();
        let mut out = std::fs::File::create_new(out_dir.join(&name))?;
        let size = std::io::copy(&mut entry.take(expected_size + 1), &mut out)?;
        if size != expected_size {
            return Err(DepsError::Io(format!("incorrect archive size for {name}")));
        }
        remaining -= size;
        out.sync_all()?;
    }
    if found.len() != wanted.len() {
        return Err(DepsError::Io(format!(
            "archive does not contain {}",
            wanted.join(", ")
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_executable(_p: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn requires_digest_for_exact_asset() {
        let asset = |name: &str, digest: Option<String>| Asset {
            name: name.into(),
            digest,
            browser_download_url: String::new(),
        };
        let mut release = Release {
            tag_name: "v1".into(),
            assets: vec![
                asset("ffmpeg.zip", Some(format!("sha256:{H}"))),
                asset("deno.zip", None),
            ],
        };
        assert!(exact_asset(&release, "deno.zip").is_err());
        assert!(exact_asset(&release, "deno.exe").is_err());
        release.assets[1].digest = Some(H.into());
        assert!(exact_asset(&release, "deno.zip").is_err());
        release.assets[1].digest = Some(format!("sha256:{H}"));
        assert_eq!(exact_asset(&release, "deno.zip").unwrap().1, H);
        release
            .assets
            .push(asset("deno.zip", Some(format!("sha256:{H}"))));
        assert!(exact_asset(&release, "deno.zip").is_err());
    }

    #[test]
    fn cached_generation_needs_every_unchanged_executable() {
        let temp = tempfile::tempdir().unwrap();
        let mut hashes = HashMap::new();
        for name in Tool::Ffmpeg.executables() {
            let path = temp.path().join(&name);
            std::fs::write(&path, name.as_bytes()).unwrap();
            hashes.insert(name, file_digest(&path).unwrap());
        }
        assert!(!verified_generation(Tool::Ffmpeg, temp.path()));
        std::fs::write(
            temp.path().join("verified.json"),
            serde_json::to_vec(&hashes).unwrap(),
        )
        .unwrap();
        assert!(verified_generation(Tool::Ffmpeg, temp.path()));
        std::fs::write(temp.path().join(exe_name("ffprobe")), b"corrupt").unwrap();
        assert!(!verified_generation(Tool::Ffmpeg, temp.path()));
    }

    #[test]
    fn download_url_must_be_the_tools_own_release_asset() {
        let asset = |url: &str| Asset {
            name: "yt-dlp.exe".into(),
            digest: None,
            browser_download_url: url.into(),
        };
        let good = "https://github.com/yt-dlp/yt-dlp/releases/download/2025.1.1/yt-dlp.exe";
        assert!(asset_url(Tool::Ytdlp, &asset(good), "yt-dlp.exe").is_ok());
        for bad in [
            "http://github.com/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe",
            "https://github.com.evil.example/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe",
            "https://github.com:8443/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe",
            "https://user@github.com/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe",
            "https://github.com/other/repo/releases/download/1/yt-dlp.exe",
            "https://github.com/yt-dlp/yt-dlp/releases/download/1/other.exe",
            "https://objects.githubusercontent.com/yt-dlp/yt-dlp/releases/download/1/yt-dlp.exe",
            "not a url",
        ] {
            assert!(
                asset_url(Tool::Ytdlp, &asset(bad), "yt-dlp.exe").is_err(),
                "{bad}"
            );
        }
        let url = |s: &str| url::Url::parse(s).unwrap();
        assert!(allowed_download_url(&url(
            "https://release-assets.githubusercontent.com/x"
        )));
        assert!(!allowed_download_url(&url("https://example.com/x")));
        assert!(!allowed_download_url(&url("http://github.com/x")));
    }

    #[test]
    fn prune_keeps_selected_and_newest_verified_previous_generation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let make = |name: &str, valid: bool| {
            let dir = root.join(name);
            std::fs::create_dir(&dir).unwrap();
            let exe = dir.join(exe_name("deno"));
            std::fs::write(&exe, name.as_bytes()).unwrap();
            let mut hashes = HashMap::new();
            hashes.insert(exe_name("deno"), file_digest(&exe).unwrap());
            std::fs::write(
                dir.join("verified.json"),
                serde_json::to_vec(&hashes).unwrap(),
            )
            .unwrap();
            if !valid {
                std::fs::write(&exe, b"tampered").unwrap();
            }
            dir
        };
        let oldest = make("version-1", true);
        let previous = make("version-2", true);
        let corrupt = make("version-3", false);
        let selected = make("version-4", true);
        let staging = root.join(".staging-abc");
        std::fs::create_dir(&staging).unwrap();
        std::fs::write(staging.join("download"), b"partial").unwrap();
        let unrelated = root.join("notes");
        std::fs::create_dir(&unrelated).unwrap();

        prune_root(Tool::Deno, root, &selected.join(exe_name("deno")));

        assert!(selected.exists() && previous.exists() && unrelated.exists());
        assert!(!oldest.exists() && !corrupt.exists() && !staging.exists());
    }

    #[test]
    fn archive_rejects_traversal_and_incomplete_pairs() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("asset.zip");
        let out = temp.path().join("stage");
        std::fs::create_dir(&out).unwrap();
        for name in ["../ffmpeg.exe", "package/bin/ffmpeg.exe"] {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"fixture").unwrap();
            writer.finish().unwrap();
            assert!(
                extract_zip(&archive, &out, &["ffmpeg.exe".into(), "ffprobe.exe".into()]).is_err()
            );
            assert!(!temp.path().join("ffmpeg.exe").exists());
        }
    }
}
