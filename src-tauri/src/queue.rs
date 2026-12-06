//! Job queue: one job per link, up to N yt-dlp processes at once.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::deps::{self, DepsState};
use crate::errors::{self, ErrorKind};
use crate::link_parser::{self, LinkKind, ParsedLink, Platform};
use crate::output;
use crate::runner::{self, LineInfo, RunEvent, RunStatus, Stream};
use crate::settings::{self, DownloadOptions, Format, Naming};
use crate::ytdlp_args::{self, JobArgs};

const UPDATE_THROTTLE: Duration = Duration::from_millis(100);
const MAX_LOG_FILES: usize = 30;
const MAX_JOBS: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Fetching,
    Downloading,
    Merging,
    Converting,
    Done,
    Failed,
    Cancelled,
    Skipped,
}

impl JobState {
    fn is_final(self) -> bool {
        matches!(
            self,
            JobState::Done | JobState::Failed | JobState::Cancelled | JobState::Skipped
        )
    }
}

/// One row in the log list. Sent whole with every `job:update`.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    pub index: usize,
    pub number: usize,
    pub platform: Platform,
    pub kind: LinkKind,
    pub url: String,
    pub state: JobState,
    pub title: Option<String>,
    pub percent: Option<f64>,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub file_path: Option<PathBuf>,
    pub error: Option<String>,
    pub error_key: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct BatchStarted {
    batch_id: u64,
    pad: usize,
    out_dir: PathBuf,
    jobs: Vec<JobView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchFinished {
    pub batch_id: u64,
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
    pub out_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
struct LogLine<'a> {
    index: usize,
    stream: Stream,
    text: &'a str,
}

#[derive(Debug, Clone, Serialize)]
struct BatchPaused {
    batch_id: u64,
    error: &'static str,
    error_key: &'static str,
}

/// A job before it runs.
#[derive(Debug, Clone)]
struct Seed {
    platform: Platform,
    kind: LinkKind,
    url: String,
    number: usize,
    title: Option<String>,
    published: Arc<Mutex<HashMap<OsString, PathBuf>>>,
}

pub struct Batch {
    pub id: u64,
    pad: usize,
    seeds: Vec<Seed>,
    jobs: Mutex<Vec<JobView>>,
    options: RwLock<DownloadOptions>,
    cancel: CancellationToken,
    paused: watch::Sender<bool>,
    log: Mutex<Option<BufWriter<File>>>,
    /// yt-dlp is updated at most once per batch after a "site changed" error.
    ytdlp_update_tried: tokio::sync::Mutex<bool>,
}

impl Batch {
    fn set<F: FnOnce(&mut JobView)>(&self, app: &AppHandle, index: usize, f: F) {
        let view = {
            let mut jobs = self.jobs.lock().unwrap();
            let Some(job) = jobs.get_mut(index) else {
                return;
            };
            f(job);
            job.clone()
        };
        let _ = app.emit("job:update", view);
    }

    fn state(&self, index: usize) -> JobState {
        self.jobs
            .lock()
            .unwrap()
            .get(index)
            .map(|j| j.state)
            .unwrap_or(JobState::Failed)
    }

    fn write_log(&self, index: usize, stream: Stream, text: &str) {
        if let Some(w) = self.log.lock().unwrap().as_mut() {
            let tag = if stream == Stream::Stderr {
                "ERR"
            } else {
                "OUT"
            };
            let _ = writeln!(w, "[{index:04}] {tag} {text}");
        }
    }

    fn fail(&self, app: &AppHandle, index: usize, kind: ErrorKind) {
        let state = if kind == ErrorKind::PhotoPost {
            JobState::Skipped
        } else {
            JobState::Failed
        };
        self.set(app, index, |j| {
            j.state = state;
            j.error = Some(kind.message().to_string());
            j.error_key = Some(kind.i18n_key());
            j.speed = None;
            j.eta = None;
        });
    }
}

#[derive(Default)]
pub struct QueueState {
    current: Mutex<Option<Arc<Batch>>>,
    active: Mutex<Option<CancellationToken>>,
    next_id: AtomicU64,
}

impl QueueState {
    pub fn is_running(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }

    fn begin(&self) -> Result<CancellationToken, String> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err("A batch is already running".into());
        }
        let cancel = CancellationToken::new();
        *active = Some(cancel.clone());
        Ok(cancel)
    }

    fn finish(&self) {
        self.active.lock().unwrap().take();
    }

    pub fn cancel(&self) {
        if let Some(active) = self.active.lock().unwrap().as_ref() {
            active.cancel();
        }
    }

    /// Resume a batch paused after a disk error, optionally with a new folder.
    pub fn resume(&self, out_dir: Option<PathBuf>) -> Result<(), String> {
        let guard = self.current.lock().unwrap();
        let Some(b) = guard.as_ref() else {
            return Err("no batch".into());
        };
        if b.cancel.is_cancelled() || !*b.paused.borrow() {
            return Err("No paused batch".into());
        }
        if let Some(dir) = out_dir {
            validate_output_dir(&dir)?;
            b.options.write().unwrap().out_dir = dir;
        }
        b.paused.send_replace(false);
        Ok(())
    }
}

fn validate_output_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err(ErrorKind::DiskWrite.message().into());
    }
    std::fs::create_dir_all(dir).map_err(|_| ErrorKind::DiskWrite.message().to_owned())
}

/// Start a batch for freshly parsed links.
pub async fn start(
    app: &AppHandle,
    links: Vec<ParsedLink>,
    opts: DownloadOptions,
) -> Result<u64, String> {
    let queue = app.state::<QueueState>();
    let cancel = queue.begin()?;
    let result = async {
        let deps = app.state::<DepsState>();
        let tools = deps.tool_paths().ok_or("Tools are not ready yet")?;
        validate_output_dir(&opts.out_dir)?;
        if links.len() > MAX_JOBS {
            return Err("A batch can contain at most 5000 links".into());
        }

        // Expand explicit playlists into one row per entry.
        let mut expanded: Vec<(Platform, LinkKind, String, Option<String>)> = Vec::new();
        let mut seen = HashSet::new();
        for l in link_parser::validate_links(links) {
            if cancel.is_cancelled() {
                return Err("Batch cancelled".into());
            }
            if l.kind == LinkKind::Playlist {
                let entries = list_playlist(&tools, &l.url, opts.cookies_from, &cancel).await;
                if cancel.is_cancelled() {
                    return Err("Batch cancelled".into());
                }
                if !entries.is_empty() {
                    for (id, title) in entries {
                        if seen.insert(format!("youtube:{id}")) {
                            expanded.push((
                                Platform::Youtube,
                                LinkKind::Video,
                                format!("https://www.youtube.com/watch?v={id}"),
                                Some(title).filter(|t| !t.is_empty() && t != "NA"),
                            ));
                        }
                    }
                    if expanded.len() > MAX_JOBS {
                        return Err("A batch can contain at most 5000 items".into());
                    }
                    continue;
                }
            }
            if seen.insert(l.key.clone()) {
                expanded.push((l.platform, l.kind, l.url, None));
            }
        }
        if expanded.len() > MAX_JOBS {
            return Err("A batch can contain at most 5000 items".into());
        }
        if expanded.is_empty() {
            return Err("No supported links found".to_string());
        }

        let offset = match opts.naming {
            Naming::Original => 0,
            _ => ytdlp_args::highest_existing_number(&opts.out_dir),
        };
        let highest = offset
            .checked_add(expanded.len())
            .ok_or("Numbered filenames exceed the numbering range")?;
        let seeds: Vec<Seed> = expanded
            .into_iter()
            .enumerate()
            .map(|(i, (platform, kind, url, title))| Seed {
                platform,
                kind,
                url,
                number: offset + i + 1,
                title,
                published: Arc::default(),
            })
            .collect();
        let pad = ytdlp_args::pad_width(highest);
        Ok::<_, String>(launch(app, seeds, opts, pad, cancel))
    }
    .await;
    if result.is_err() {
        queue.finish();
    }
    result
}

/// Re-queue only the failed jobs of the last batch, keeping their numbers.
pub async fn retry_failed(app: &AppHandle) -> Result<u64, String> {
    let queue = app.state::<QueueState>();
    let cancel = queue.begin()?;
    if app.state::<DepsState>().tool_paths().is_none() {
        queue.finish();
        return Err("Tools are not ready yet".into());
    }
    let last = queue.current.lock().unwrap().clone();
    let Some(last) = last else {
        queue.finish();
        return Err("Nothing to retry".into());
    };
    let jobs = last.jobs.lock().unwrap().clone();
    let seeds: Vec<Seed> = jobs
        .iter()
        .filter(|j| j.state == JobState::Failed)
        .map(|j| {
            let s = &last.seeds[j.index - 1];
            Seed {
                title: j.title.clone().or_else(|| s.title.clone()),
                ..s.clone()
            }
        })
        .collect();
    if seeds.is_empty() {
        queue.finish();
        return Err("Nothing to retry".into());
    }
    let mut opts = last.options.read().unwrap().clone();
    // Pick up folder / parallel / cookie changes made since the batch ended.
    let s = settings::load();
    opts.parallel = s.parallel;
    opts.cookies_from = s.cookies_from;
    opts.out_dir = s.out_dir;
    Ok(launch(app, seeds, opts, last.pad, cancel))
}

fn launch(
    app: &AppHandle,
    seeds: Vec<Seed>,
    opts: DownloadOptions,
    pad: usize,
    cancel: CancellationToken,
) -> u64 {
    let queue = app.state::<QueueState>();
    let id = queue.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    let jobs: Vec<JobView> = seeds
        .iter()
        .enumerate()
        .map(|(i, s)| JobView {
            index: i + 1,
            number: s.number,
            platform: s.platform,
            kind: s.kind,
            url: s.url.clone(),
            state: JobState::Queued,
            title: s.title.clone(),
            percent: None,
            speed: None,
            eta: None,
            file_path: None,
            error: None,
            error_key: None,
        })
        .collect();

    let batch = Arc::new(Batch {
        id,
        pad,
        seeds,
        jobs: Mutex::new(jobs.clone()),
        options: RwLock::new(opts.clone()),
        cancel,
        paused: watch::channel(false).0,
        log: Mutex::new(open_log_file(id)),
        ytdlp_update_tried: tokio::sync::Mutex::new(false),
    });
    *queue.current.lock().unwrap() = Some(batch.clone());

    let _ = app.emit(
        "batch:started",
        BatchStarted {
            batch_id: id,
            pad,
            out_dir: opts.out_dir.clone(),
            jobs,
        },
    );

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let summary = run_batch(&app, batch).await;
        app.state::<QueueState>().finish();
        let _ = app.emit("batch:finished", summary);
    });
    id
}

async fn run_batch(app: &AppHandle, batch: Arc<Batch>) -> BatchFinished {
    let parallel = batch.options.read().unwrap().parallel.clamp(1, 5) as usize;
    let sem = Arc::new(Semaphore::new(parallel));
    let mut set = JoinSet::new();
    for i in 0..batch.seeds.len() {
        let (app, batch, sem) = (app.clone(), batch.clone(), sem.clone());
        set.spawn(async move { run_job(&app, &batch, i, sem).await });
    }
    while set.join_next().await.is_some() {}

    let unfinished: Vec<_> = batch
        .jobs
        .lock()
        .unwrap()
        .iter()
        .filter(|job| !job.state.is_final())
        .map(|job| job.index - 1)
        .collect();
    for index in unfinished {
        batch.fail(app, index, ErrorKind::Unknown);
    }
    let jobs = batch.jobs.lock().unwrap().clone();
    let count = |s: JobState| jobs.iter().filter(|j| j.state == s).count();
    let summary = BatchFinished {
        batch_id: batch.id,
        done: count(JobState::Done),
        failed: count(JobState::Failed),
        skipped: count(JobState::Skipped),
        cancelled: jobs
            .iter()
            .filter(|j| !j.state.is_final() || j.state == JobState::Cancelled)
            .count(),
        out_dir: batch.options.read().unwrap().out_dir.clone(),
    };
    if let Some(mut w) = batch.log.lock().unwrap().take() {
        let _ = writeln!(
            w,
            "== finished: {} done, {} failed, {} skipped, {} cancelled",
            summary.done, summary.failed, summary.skipped, summary.cancelled
        );
        let _ = w.flush();
    }
    summary
}

/// Wait until the batch is not paused, then take a slot.
async fn acquire_slot(batch: &Batch, sem: &Arc<Semaphore>) -> OwnedSemaphorePermit {
    let mut rx = batch.paused.subscribe();
    loop {
        while *rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                break;
            }
        }
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .expect("semaphore never closed");
        if !*batch.paused.borrow() {
            return permit;
        }
        drop(permit);
    }
}

async fn run_job(app: &AppHandle, batch: &Arc<Batch>, i: usize, sem: Arc<Semaphore>) {
    let seed = batch.seeds[i].clone();
    if seed.kind == LinkKind::Photo {
        batch.fail(app, i, ErrorKind::PhotoPost);
        return;
    }

    let deps = app.state::<DepsState>();
    let mut retried = false;
    let mut stage: Option<(PathBuf, tempfile::TempDir)> = None;

    loop {
        let _permit = tokio::select! {
            biased;
            _ = batch.cancel.cancelled() => {
                mark_cancelled(app, batch, i);
                return;
            }
            permit = acquire_slot(batch, &sem) => permit,
        };
        let Some(tools) = deps.tool_paths() else {
            batch.fail(app, i, ErrorKind::Unknown);
            return;
        };
        batch.set(app, i, |j| {
            j.state = JobState::Fetching;
            j.percent = None;
            j.speed = None;
            j.eta = None;
            j.error = None;
            j.error_key = None;
        });

        let opts = batch.options.read().unwrap().clone();
        if !stage.as_ref().is_some_and(|(dir, _)| dir == &opts.out_dir) {
            let work = tempfile::Builder::new()
                .prefix(".unki-work-")
                .tempdir_in(&opts.out_dir);
            match work {
                Ok(work) => stage = Some((opts.out_dir.clone(), work)),
                Err(error) => {
                    pause_for_disk_error(
                        app,
                        batch,
                        i,
                        &format!("creating job staging folder: {error}"),
                    );
                    continue;
                }
            }
        }
        let stage_path = stage.as_ref().expect("stage initialized").1.path();
        let args = ytdlp_args::build_args(
            &JobArgs {
                url: &seed.url,
                platform: seed.platform,
                kind: seed.kind,
                number: seed.number,
                pad: batch.pad,
                id_suffix: false,
                quality: opts.quality,
                format: opts.format,
                naming: opts.naming,
                out_dir: stage_path,
                cookies_from: opts.cookies_from,
            },
            &tools,
        );
        batch.write_log(i + 1, Stream::Stdout, &format!("== start {}", seed.url));

        let mut last_emit = Instant::now()
            .checked_sub(UPDATE_THROTTLE)
            .unwrap_or_else(Instant::now);
        let outcome = runner::run(
            &tools.ytdlp,
            &args,
            &batch.cancel,
            |RunEvent::Line { stream, text, info }| {
                let text = redact_log(&text);
                batch.write_log(i + 1, stream, &text);
                let mut send_line = true;
                match info {
                    LineInfo::Progress(p) => {
                        let state_changed = batch.state(i) != JobState::Downloading;
                        if state_changed || last_emit.elapsed() >= UPDATE_THROTTLE {
                            last_emit = Instant::now();
                            batch.set(app, i, |j| {
                                j.state = JobState::Downloading;
                                j.percent = p.percent;
                                j.speed = p.speed;
                                j.eta = p.eta;
                            });
                        } else {
                            send_line = false;
                        }
                    }
                    LineInfo::Title(t) => batch.set(app, i, |j| j.title = Some(t)),
                    LineInfo::File(f) => batch.set(app, i, |j| j.file_path = Some(f)),
                    LineInfo::Merging(_) => batch.set(app, i, |j| {
                        j.state = JobState::Merging;
                        j.percent = Some(100.0);
                        j.speed = None;
                        j.eta = None;
                    }),
                    LineInfo::Converting(_) => batch.set(app, i, |j| {
                        j.state = JobState::Converting;
                        j.percent = Some(100.0);
                        j.speed = None;
                        j.eta = None;
                    }),
                    _ => {}
                }
                if send_line {
                    let _ = app.emit(
                        "log:line",
                        LogLine {
                            index: i + 1,
                            stream,
                            text: &text,
                        },
                    );
                }
            },
        )
        .await;

        match outcome.status {
            RunStatus::Cancelled => {
                mark_cancelled(app, batch, i);
                return;
            }
            RunStatus::Success => {
                let extension = match opts.format {
                    Format::Mp4 => "mp4",
                    Format::Mp3 => "mp3",
                };
                let files: std::io::Result<Vec<_>> = outcome
                    .files
                    .iter()
                    .map(|file| output::checked_output(stage_path, file, extension))
                    .collect();
                let Ok(files) = files else {
                    if batch.cancel.is_cancelled() {
                        mark_cancelled(app, batch, i);
                        return;
                    }
                    batch.write_log(
                        i + 1,
                        Stream::Stderr,
                        "Downloader did not report valid final media in the job folder",
                    );
                    batch.fail(app, i, ErrorKind::Unknown);
                    return;
                };
                if files.is_empty() {
                    batch.write_log(
                        i + 1,
                        Stream::Stderr,
                        "Downloader exited without producing media",
                    );
                    batch.fail(app, i, ErrorKind::Unknown);
                    return;
                }
                match publish_outputs(&seed, &opts.out_dir, files, &batch.cancel) {
                    Ok(Some(file)) => batch.set(app, i, |job| {
                        job.state = JobState::Done;
                        job.percent = Some(100.0);
                        job.speed = None;
                        job.eta = None;
                        job.file_path = Some(file);
                    }),
                    Ok(None) => mark_cancelled(app, batch, i),
                    Err(error) => {
                        stage = None;
                        pause_for_disk_error(
                            app,
                            batch,
                            i,
                            &format!("saving completed media: {error}"),
                        );
                        continue;
                    }
                }
                return;
            }
            RunStatus::Failed => {
                let raw = outcome.errors.join("\n");
                let kind = errors::classify(&raw);
                if !outcome.files.is_empty() && !batch.cancel.is_cancelled() {
                    let extension = if opts.format == Format::Mp4 {
                        "mp4"
                    } else {
                        "mp3"
                    };
                    let files = outcome
                        .files
                        .iter()
                        .filter_map(|file| output::checked_output(stage_path, file, extension).ok())
                        .collect();
                    match publish_outputs(&seed, &opts.out_dir, files, &batch.cancel) {
                        Ok(Some(file)) => batch.set(app, i, |job| job.file_path = Some(file)),
                        Ok(None) => {}
                        Err(error) => {
                            stage = None;
                            pause_for_disk_error(
                                app,
                                batch,
                                i,
                                &format!("saving completed media: {error}"),
                            );
                            continue;
                        }
                    }
                }
                let can_update = app
                    .state::<crate::commands::SettingsState>()
                    .0
                    .lock()
                    .unwrap()
                    .auto_update_ytdlp;
                if kind.is_retryable() && !retried && (kind != ErrorKind::SiteChanged || can_update)
                {
                    retried = true;
                    if kind == ErrorKind::SiteChanged {
                        batch.set(app, i, |j| {
                            j.error = Some(kind.message().to_string());
                            j.error_key = Some(kind.i18n_key());
                        });
                        let mut tried = tokio::select! {
                            _ = batch.cancel.cancelled() => { mark_cancelled(app, batch, i); return; }
                            guard = batch.ytdlp_update_tried.lock() => guard,
                        };
                        if !*tried {
                            *tried = true;
                            tokio::select! {
                                _ = batch.cancel.cancelled() => { mark_cancelled(app, batch, i); return; }
                                _ = deps::update_ytdlp(app, &deps) => {}
                            }
                        }
                    } else {
                        tokio::select! {
                            _ = batch.cancel.cancelled() => {}
                            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        }
                    }
                    batch.set(app, i, |j| {
                        j.error = None;
                        j.error_key = None;
                    });
                    continue;
                }
                if kind == ErrorKind::DiskWrite {
                    pause_for_disk_error(app, batch, i, &redact_log(&raw));
                    continue;
                }
                batch.fail(app, i, kind);
                return;
            }
        }
    }
}

fn publish_outputs(
    seed: &Seed,
    out_dir: &Path,
    files: Vec<PathBuf>,
    cancel: &CancellationToken,
) -> std::io::Result<Option<PathBuf>> {
    let mut published = seed.published.lock().unwrap();
    let mut first = None;
    for file in files {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let name = file
            .file_name()
            .ok_or(std::io::ErrorKind::InvalidData)?
            .to_os_string();
        let destination = if let Some(existing) = published.get(&name).filter(|path| path.is_file())
        {
            existing.clone()
        } else {
            let path = output::publish(&file, out_dir)?;
            published.insert(name, path.clone());
            path
        };
        first.get_or_insert(destination);
    }
    Ok(first)
}

fn mark_cancelled(app: &AppHandle, batch: &Batch, index: usize) {
    batch.set(app, index, |job| {
        job.state = JobState::Cancelled;
        job.speed = None;
        job.eta = None;
        job.error = None;
        job.error_key = None;
    });
}

fn pause_for_disk_error(app: &AppHandle, batch: &Batch, index: usize, detail: &str) {
    let kind = ErrorKind::DiskWrite;
    batch.write_log(index + 1, Stream::Stderr, detail);
    batch.set(app, index, |job| {
        job.state = JobState::Queued;
        job.speed = None;
        job.eta = None;
        job.error = Some(kind.message().into());
        job.error_key = Some(kind.i18n_key());
    });
    if !batch.paused.send_replace(true) {
        let _ = app.emit(
            "batch:paused",
            BatchPaused {
                batch_id: batch.id,
                error: kind.message(),
                error_key: kind.i18n_key(),
            },
        );
    }
}

fn redact_log(text: &str) -> String {
    static QUERY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r##"(?i)(https?://[^\s<>?'"#]+)\?[^\s<>'"]+"##).unwrap()
    });
    QUERY.replace_all(text, "${1}?[redacted]").into_owned()
}

async fn list_playlist(
    tools: &ytdlp_args::ToolPaths,
    url: &str,
    cookies: Option<settings::Browser>,
    cancel: &CancellationToken,
) -> Vec<(String, String)> {
    let args = ytdlp_args::playlist_list_args(url, tools, cookies);
    let (ok, out, _) = runner::capture(&tools.ytdlp, &args, cancel, Duration::from_secs(120)).await;
    if !ok {
        return Vec::new();
    }
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("UMDENTRY|"))
        .filter_map(|l| {
            let (id, title) = l.split_once('|')?;
            link_parser::is_youtube_video_id(id).then(|| {
                (
                    id.to_string(),
                    serde_json::from_str(title).unwrap_or_default(),
                )
            })
        })
        .collect()
}

fn open_log_file(id: u64) -> Option<BufWriter<File>> {
    let dir = settings::log_dir();
    std::fs::create_dir_all(&dir).ok()?;
    // Keep only the newest log files.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut logs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.strip_prefix("batch-")
                            .and_then(|name| name.strip_suffix(".log"))
                            .and_then(|name| name.split_once('-'))
                            .is_some_and(|(ts, id)| {
                                ts.parse::<u64>().is_ok() && id.parse::<u64>().is_ok()
                            })
                    })
            })
            .collect();
        logs.sort();
        while logs.len() >= MAX_LOG_FILES {
            let _ = std::fs::remove_file(logs.remove(0));
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    File::create_new(dir.join(format!("batch-{ts}-{id}.log")))
        .ok()
        .map(BufWriter::new)
}
