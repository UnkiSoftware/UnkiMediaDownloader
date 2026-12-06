//! Spawns yt-dlp, parses its output line by line and kills the whole process
//! tree on cancel.
//!
//! On Windows each child is put in a Job Object with kill-on-close, so Stop kills
//! yt-dlp and the ffmpeg processes it started. On Unix the child gets its own
//! process group, which is killed as a whole.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub percent: Option<f64>,
    pub speed: Option<String>,
    pub eta: Option<String>,
    pub downloaded: Option<u64>,
    pub total: Option<u64>,
}

/// What one output line means.
#[derive(Debug, Clone, PartialEq)]
pub enum LineInfo {
    Progress(Progress),
    Title(String),
    File(PathBuf),
    /// `[download] Destination: ...` and similar: a file being written (used for cleanup).
    Destination(PathBuf),
    AlreadyDownloaded(PathBuf),
    /// `[Merger]` line, with the merge target when present.
    Merging(Option<PathBuf>),
    /// `[ExtractAudio]` line, with the audio destination when present.
    Converting(Option<PathBuf>),
    Error(String),
    Other,
}

fn clean(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || t == "NA" || t == "N/A" || t.eq_ignore_ascii_case("unknown") || t == "None" {
        None
    } else {
        Some(t.to_string())
    }
}

/// Parse one line of yt-dlp output. Pure, unit-tested.
pub fn parse_line(line: &str) -> LineInfo {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix("UMD|") {
        let mut it = rest.split('|');
        let percent = it
            .next()
            .and_then(clean)
            .and_then(|p| p.trim_end_matches('%').trim().parse::<f64>().ok());
        let speed = it.next().and_then(clean).filter(|s| !s.contains("Unknown"));
        let eta = it.next().and_then(clean);
        let downloaded = it
            .next()
            .and_then(clean)
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v as u64);
        let total = it
            .next()
            .and_then(clean)
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v as u64);
        return LineInfo::Progress(Progress {
            percent,
            speed,
            eta,
            downloaded,
            total,
        });
    }
    if let Some(title) = line
        .strip_prefix("UMDTITLE|")
        .and_then(|json| serde_json::from_str(json).ok())
    {
        return LineInfo::Title(title);
    }
    if let Some(path) = line
        .strip_prefix("UMDFILE|")
        .and_then(|json| serde_json::from_str(json).ok())
    {
        return LineInfo::File(path);
    }
    if line.starts_with("[Merger]") {
        return LineInfo::Merging(between_quotes(line).map(PathBuf::from));
    }
    if line.starts_with("[ExtractAudio]") {
        return LineInfo::Converting(
            line.split_once("Destination: ")
                .map(|(_, p)| PathBuf::from(p.trim())),
        );
    }
    if let Some(rest) = line.strip_prefix("[download] ") {
        if let Some(p) = rest.strip_prefix("Destination: ") {
            return LineInfo::Destination(PathBuf::from(p.trim()));
        }
        if let Some(p) = rest.strip_suffix(" has already been downloaded") {
            return LineInfo::AlreadyDownloaded(PathBuf::from(p.trim()));
        }
    }
    if let Some(idx) = line.find("ERROR:") {
        return LineInfo::Error(line[idx + "ERROR:".len()..].trim().to_string());
    }
    LineInfo::Other
}

fn between_quotes(s: &str) -> Option<&str> {
    let start = s.find('"')? + 1;
    let end = s.rfind('"')?;
    (end > start).then(|| &s[start..end])
}

/// Events the runner reports while a process runs.
#[derive(Debug, Clone)]
pub enum RunEvent {
    Line {
        stream: Stream,
        text: String,
        info: LineInfo,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Success,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub status: RunStatus,
    pub errors: Vec<String>,
    pub files: Vec<PathBuf>,
}

/// Build a command that never flashes a console window and owns its own process tree.
pub fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(unix)]
    cmd.process_group(0);
    cmd
}

/// Run `program args`, calling `on_event` for every output line. Kills the process
/// tree when `cancel` fires.
pub async fn run<F>(
    program: &Path,
    args: &[OsString],
    cancel: &CancellationToken,
    mut on_event: F,
) -> RunOutcome
where
    F: FnMut(RunEvent),
{
    let mut outcome = RunOutcome {
        status: RunStatus::Failed,
        errors: Vec::new(),
        files: Vec::new(),
    };

    if cancel.is_cancelled() {
        outcome.status = RunStatus::Cancelled;
        return outcome;
    }

    let mut cmd = command(program);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            outcome.errors.push(format!("could not start yt-dlp: {e}"));
            return outcome;
        }
    };
    let tree = match ProcessTree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill().await;
            outcome
                .errors
                .push(format!("could not supervise child process: {error}"));
            return outcome;
        }
    };

    let (tx, mut rx) = mpsc::channel::<(Stream, String)>(128);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(read_lines(out, Stream::Stdout, tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(read_lines(err, Stream::Stderr, tx.clone()));
    }
    drop(tx);

    let mut cancelled = false;
    let mut exited = None;
    let mut drain_until = None;
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                cancelled = true;
                tree.kill();
                let _ = child.start_kill();
                break;
            }
            status = child.wait(), if exited.is_none() => {
                tree.kill();
                exited = Some(status);
                drain_until = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(5));
            }
            _ = async {
                if let Some(deadline) = drain_until { tokio::time::sleep_until(deadline).await; }
            }, if drain_until.is_some() => break,
            msg = rx.recv() => {
                let Some((stream, text)) = msg else { break };
                let info = parse_line(&text);
                match &info {
                    LineInfo::File(path) if stream == Stream::Stdout && outcome.files.len() < 5000 => outcome.files.push(path.clone()),
                    LineInfo::Error(error) if outcome.errors.len() < 50 => outcome.errors.push(error.clone()),
                    _ => {}
                }
                on_event(RunEvent::Line { stream, text, info });
            }
        }
    }

    drop(rx);
    let status = match exited {
        Some(status) => Some(status),
        None => tokio::select! {
            result = child.wait() => {
                if !cancelled { tree.kill(); }
                Some(result)
            },
            _ = cancel.cancelled(), if !cancelled => {
                cancelled = true;
                tree.kill();
                let _ = child.kill().await;
                None
            }
        },
    };
    // Windows: dropping the job object kills any leftover child processes (no Drop impl on unix).
    #[allow(clippy::drop_non_drop)]
    drop(tree);

    outcome.status = if cancelled {
        RunStatus::Cancelled
    } else {
        match status {
            Some(Ok(s)) if s.success() && outcome.errors.is_empty() => RunStatus::Success,
            Some(Ok(s)) => {
                if outcome.errors.is_empty() {
                    outcome.errors.push(format!("yt-dlp exited with {s}"));
                }
                RunStatus::Failed
            }
            Some(Err(e)) => {
                outcome
                    .errors
                    .push(format!("waiting for yt-dlp failed: {e}"));
                RunStatus::Failed
            }
            None => RunStatus::Cancelled,
        }
    };
    outcome
}

async fn read_lines<R: AsyncRead + Unpin>(
    r: R,
    stream: Stream,
    tx: mpsc::Sender<(Stream, String)>,
) {
    let mut reader = BufReader::new(r);
    let mut buf = Vec::with_capacity(512);
    loop {
        buf.clear();
        match (&mut reader).take(65536).read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                if text.is_empty() {
                    continue;
                }
                if tx.send((stream, text)).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// Run a short command and collect stdout (for `--version` checks and playlist listing).
pub async fn capture(
    program: &Path,
    args: &[OsString],
    cancel: &CancellationToken,
    timeout: std::time::Duration,
) -> (bool, String, String) {
    let child_cancel = cancel.child_token();
    let capture = capture_until(program, args, &child_cancel);
    tokio::pin!(capture);
    tokio::select! {
        result = &mut capture => result,
        _ = tokio::time::sleep(timeout) => {
            child_cancel.cancel();
            capture.await
        }
    }
}

async fn capture_until(
    program: &Path,
    args: &[OsString],
    cancel: &CancellationToken,
) -> (bool, String, String) {
    let (mut stdout, mut stderr) = (String::new(), String::new());
    let outcome = run(
        program,
        args,
        cancel,
        |RunEvent::Line { stream, text, .. }| {
            let output = match stream {
                Stream::Stdout => &mut stdout,
                Stream::Stderr => &mut stderr,
            };
            if output.len() + text.len() < 8 * 1024 * 1024 {
                output.push_str(&text);
                output.push('\n');
            }
        },
    )
    .await;
    (outcome.status == RunStatus::Success, stdout, stderr)
}

// ---------------------------------------------------------------------------
// Process tree handling
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod tree {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// A Windows Job Object with kill-on-close: closing it kills yt-dlp and every ffmpeg it started.
    pub struct ProcessTree(Option<usize>);

    impl ProcessTree {
        pub fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
            let process = child.raw_handle().ok_or(std::io::ErrorKind::NotFound)?;
            unsafe {
                let job: HANDLE = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if ok == 0 || AssignProcessToJobObject(job, process as HANDLE) == 0 {
                    let err = std::io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(err);
                }
                Ok(ProcessTree(Some(job as usize)))
            }
        }

        pub fn kill(&self) {
            if let Some(job) = self.0 {
                unsafe {
                    TerminateJobObject(job as HANDLE, 1);
                }
            }
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            if let Some(job) = self.0.take() {
                unsafe {
                    CloseHandle(job as HANDLE);
                }
            }
        }
    }
}

#[cfg(unix)]
mod tree {
    /// The child's process group (the child was spawned with `process_group(0)`).
    pub struct ProcessTree(Option<i32>);

    impl ProcessTree {
        pub fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
            Ok(ProcessTree(child.id().map(|id| id as i32)))
        }

        pub fn kill(&self) {
            if let Some(pgid) = self.0 {
                unsafe {
                    libc::killpg(pgid, libc::SIGKILL);
                }
            }
        }
    }
}

use tree::ProcessTree;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_progress_line() {
        let l = parse_line("UMD|  42.3%|   3.10MiB/s|00:04|1048576|2480000.0");
        assert_eq!(
            l,
            LineInfo::Progress(Progress {
                percent: Some(42.3),
                speed: Some("3.10MiB/s".into()),
                eta: Some("00:04".into()),
                downloaded: Some(1048576),
                total: Some(2480000),
            })
        );
    }

    #[test]
    fn parses_progress_with_unknowns() {
        let LineInfo::Progress(p) = parse_line("UMD|  0.0%|Unknown B/s|Unknown|1024|NA") else {
            panic!()
        };
        assert_eq!(p.percent, Some(0.0));
        assert_eq!(p.speed, None);
        assert_eq!(p.eta, None);
        assert_eq!(p.total, None);
    }

    #[test]
    fn parses_markers() {
        assert_eq!(
            parse_line("UMDTITLE|\"Привет мир\""),
            LineInfo::Title("Привет мир".into())
        );
        assert_eq!(
            parse_line(r#"UMDFILE|"C:\\Видео\\a.mp4""#),
            LineInfo::File(PathBuf::from("C:\\Видео\\a.mp4"))
        );
        assert_eq!(
            parse_line("[Merger] Merging formats into \"C:\\out\\Title.mp4\""),
            LineInfo::Merging(Some(PathBuf::from("C:\\out\\Title.mp4")))
        );
        assert_eq!(
            parse_line("[ExtractAudio] Destination: C:\\out\\a.mp3"),
            LineInfo::Converting(Some(PathBuf::from("C:\\out\\a.mp3")))
        );
        assert_eq!(
            parse_line("[download] Destination: C:\\out\\a.f137.mp4"),
            LineInfo::Destination(PathBuf::from("C:\\out\\a.f137.mp4"))
        );
        assert_eq!(
            parse_line("[download] C:\\out\\a.mp4 has already been downloaded"),
            LineInfo::AlreadyDownloaded(PathBuf::from("C:\\out\\a.mp4"))
        );
        assert_eq!(
            parse_line("ERROR: [youtube] x: Video unavailable"),
            LineInfo::Error("[youtube] x: Video unavailable".into())
        );
        assert_eq!(parse_line("[youtube] Extracting URL"), LineInfo::Other);
    }

    #[test]
    fn ignores_non_json_final_marker() {
        assert_eq!(parse_line("UMDFILE|some raw path.mp4"), LineInfo::Other);
    }
}
