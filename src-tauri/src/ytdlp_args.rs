//! Builds yt-dlp argument lists. Pure functions, unit-tested.
//!
//! Paths are kept as `OsString` end to end so folders with Cyrillic, Hebrew or
//! emoji characters are passed to yt-dlp without lossy conversion.

use std::ffi::OsString;
use std::path::Path;

use crate::link_parser::{LinkKind, Platform};
use crate::settings::{Browser, Format, Naming, Quality};

/// Paths of the helper tools a job needs.
#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub ytdlp: std::path::PathBuf,
    /// Folder (or binary) passed to `--ffmpeg-location`.
    pub ffmpeg_location: std::path::PathBuf,
    pub deno: Option<std::path::PathBuf>,
}

/// Everything about one job that affects its arguments.
#[derive(Debug, Clone)]
pub struct JobArgs<'a> {
    pub url: &'a str,
    pub platform: Platform,
    pub kind: LinkKind,
    /// File number for numbered naming (already offset by existing files).
    pub number: usize,
    /// Zero-pad width (3, or 4 when the batch goes over 999).
    pub pad: usize,
    /// Add ` [%(id)s]` to the title because a file with the plain title exists.
    pub id_suffix: bool,
    pub quality: Quality,
    pub format: Format,
    pub naming: Naming,
    pub out_dir: &'a Path,
    pub cookies_from: Option<Browser>,
}

pub const PROGRESS_TEMPLATE: &str = "download:UMD|%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s|%(progress.downloaded_bytes)s|%(progress.total_bytes_estimate)s";
pub const PRINT_TITLE: &str = "before_dl:UMDTITLE|%(title)j";
pub const PRINT_FILE: &str = "after_move:UMDFILE|%(filepath)j";
pub const ISOLATION_ARGS: &[&str] = &[
    "--ignore-config",
    "--no-plugin-dirs",
    "--no-remote-components",
    "--no-js-runtimes",
];

/// `-f ...` and related arguments for the chosen quality / format.
pub fn format_args(quality: Quality, format: Format) -> Vec<String> {
    match format {
        Format::Mp3 => vec![
            "-f".into(),
            "ba/b".into(),
            "-x".into(),
            "--audio-format".into(),
            "mp3".into(),
            "--audio-quality".into(),
            "0".into(),
            "--embed-thumbnail".into(),
            "--embed-metadata".into(),
        ],
        Format::Mp4 => {
            let selector = match quality.height() {
                None => "bv*+ba/b".to_string(),
                Some(h) => format!("bv*[height<={h}]+ba/b[height<={h}]"),
            };
            vec![
                "-f".into(),
                selector,
                "--merge-output-format".into(),
                "mp4".into(),
                "--remux-video".into(),
                "mp4".into(),
            ]
        }
    }
}

/// Zero-padded file number.
pub fn number_str(number: usize, pad: usize) -> String {
    format!("{number:0pad$}")
}

/// Output template (`-o`) for one job.
pub fn output_template(job: &JobArgs) -> String {
    // Instagram carousels / multi-item posts get `_1`, `_2`, ... ; single items get nothing.
    let multi = match (job.platform, job.kind) {
        (Platform::Instagram, _) => "%(playlist_index&_{}|)s",
        (_, LinkKind::Playlist) => "_%(playlist_index)03d",
        _ => "",
    };
    let title = if job.id_suffix {
        "%(title).150B [%(id)s]"
    } else {
        "%(title).150B"
    };
    match job.naming {
        Naming::Original => format!("{title}{multi}.%(ext)s"),
        Naming::Numbered => format!("{}{multi}.%(ext)s", number_str(job.number, job.pad)),
        Naming::NumberedTitle => {
            let title = if job.id_suffix {
                "%(title).140B [%(id)s]"
            } else {
                "%(title).140B"
            };
            format!(
                "{} - {title}{multi}.%(ext)s",
                number_str(job.number, job.pad)
            )
        }
    }
}

/// Full argument list for downloading one job.
pub fn build_args(job: &JobArgs, tools: &ToolPaths) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::with_capacity(48);
    let mut push = |s: &str| a.push(OsString::from(s));

    for &flag in ISOLATION_ARGS {
        push(flag);
    }
    for s in [
        "--newline",
        "--no-colors",
        "--no-quiet",
        "--progress",
        "--windows-filenames",
        "--no-mtime",
        "--no-overwrites",
        "--no-simulate",
    ] {
        push(s);
    }
    if job.kind == LinkKind::Playlist {
        push("--yes-playlist");
    } else {
        push("--no-playlist");
    }
    for s in [
        "--retries",
        "3",
        "--fragment-retries",
        "3",
        "--progress-delta",
        "0.25",
        "--socket-timeout",
        "30",
    ] {
        push(s);
    }
    push("--progress-template");
    push(PROGRESS_TEMPLATE);
    push("--print");
    push(PRINT_TITLE);
    push("--print");
    push(PRINT_FILE);

    for s in format_args(job.quality, job.format) {
        push(&s);
    }
    if let Some(b) = job.cookies_from {
        push("--cookies-from-browser");
        push(b.as_arg());
    }

    a.push("--ffmpeg-location".into());
    a.push(tools.ffmpeg_location.clone().into_os_string());

    if let Some(deno) = &tools.deno {
        let mut rt = OsString::from("deno:");
        rt.push(deno.as_os_str());
        a.push("--js-runtimes".into());
        a.push(rt);
    }

    a.push("-P".into());
    a.push(job.out_dir.as_os_str().to_os_string());
    a.push("-o".into());
    a.push(output_template(job).into());

    // `--` so a URL can never be read as an option.
    a.push("--".into());
    a.push(job.url.into());
    a
}

/// Arguments that list a playlist's entries without downloading anything.
pub fn playlist_list_args(
    url: &str,
    tools: &ToolPaths,
    cookies_from: Option<Browser>,
) -> Vec<OsString> {
    let mut a: Vec<OsString> = ISOLATION_ARGS
        .iter()
        .copied()
        .chain([
            "--flat-playlist",
            "--yes-playlist",
            "--no-colors",
            "--socket-timeout",
            "30",
            "--playlist-end",
            "5000",
            "--print",
            "UMDENTRY|%(id)s|%(title)j",
        ])
        .map(OsString::from)
        .collect();
    if let Some(b) = cookies_from {
        a.push("--cookies-from-browser".into());
        a.push(b.as_arg().into());
    }
    if let Some(deno) = &tools.deno {
        let mut rt = OsString::from("deno:");
        rt.push(deno.as_os_str());
        a.push("--js-runtimes".into());
        a.push(rt);
    }
    a.push("--".into());
    a.push(url.into());
    a
}

/// Highest leading number among files in `dir` (e.g. `012.mp4`, `012 - Title.mp3`, `012_2.mp4`),
/// so a second numbered batch continues after the first.
pub fn highest_existing_number(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
            if digits.len() < 3 {
                return None;
            }
            // Next char must be a separator, not part of a longer word.
            let rest = &name[digits.len()..];
            if !(rest.starts_with('.') || rest.starts_with(" - ") || rest.starts_with('_')) {
                return None;
            }
            // Skip leftovers of unfinished downloads.
            if name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part-Frag") {
                return None;
            }
            digits.parse::<usize>().ok()
        })
        .max()
        .unwrap_or(0)
}

/// Pad width for a batch whose highest number is `max_number`.
pub fn pad_width(max_number: usize) -> usize {
    if max_number > 999 {
        4
    } else {
        3
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tools() -> ToolPaths {
        ToolPaths {
            ytdlp: PathBuf::from("bin/yt-dlp.exe"),
            ffmpeg_location: PathBuf::from("bin"),
            deno: Some(PathBuf::from("bin/deno.exe")),
        }
    }

    fn job<'a>(dir: &'a Path) -> JobArgs<'a> {
        JobArgs {
            url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            platform: Platform::Youtube,
            kind: LinkKind::Video,
            number: 7,
            pad: 3,
            id_suffix: false,
            quality: Quality::P1080,
            format: Format::Mp4,
            naming: Naming::Original,
            out_dir: dir,
            cookies_from: None,
        }
    }

    fn strs(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn mp4_height_selector() {
        let f = format_args(Quality::P1080, Format::Mp4);
        assert_eq!(f[1], "bv*[height<=1080]+ba/b[height<=1080]");
        assert_eq!(f[3], "mp4");
        assert_eq!(&f[4..], ["--remux-video", "mp4"]);
    }

    #[test]
    fn mp4_best_and_mp3_selectors() {
        assert_eq!(format_args(Quality::Best, Format::Mp4)[1], "bv*+ba/b");
        let mp3 = format_args(Quality::P720, Format::Mp3);
        assert!(mp3.contains(&"--embed-thumbnail".to_string()));
        assert!(mp3.contains(&"mp3".to_string()));
    }

    #[test]
    fn templates() {
        let d = PathBuf::from("out");
        let mut j = job(&d);
        assert_eq!(output_template(&j), "%(title).150B.%(ext)s");
        j.id_suffix = true;
        assert_eq!(output_template(&j), "%(title).150B [%(id)s].%(ext)s");
        j.id_suffix = false;
        j.naming = Naming::Numbered;
        assert_eq!(output_template(&j), "007.%(ext)s");
        j.pad = 4;
        assert_eq!(output_template(&j), "0007.%(ext)s");
        j.pad = 3;
        j.naming = Naming::NumberedTitle;
        assert_eq!(output_template(&j), "007 - %(title).140B.%(ext)s");
        j.platform = Platform::Instagram;
        j.naming = Naming::Numbered;
        assert_eq!(output_template(&j), "007%(playlist_index&_{}|)s.%(ext)s");
    }

    #[test]
    fn always_on_args_and_order() {
        let d = PathBuf::from("Загрузки שלום 🎬");
        let a = strs(&build_args(&job(&d), &tools()));
        for flag in [
            "--newline",
            "--no-colors",
            "--no-playlist",
            "--windows-filenames",
            "--no-mtime",
        ] {
            assert!(a.contains(&flag.to_string()), "missing {flag}");
        }
        assert!(a.contains(&"deno:bin/deno.exe".to_string()));
        let p = a.iter().position(|s| s == "-P").unwrap();
        assert_eq!(a[p + 1], "Загрузки שלום 🎬");
        assert_eq!(a[a.len() - 2], "--");
        assert_eq!(
            a.last().unwrap(),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn playlist_uses_yes_playlist() {
        let d = PathBuf::from("out");
        let mut j = job(&d);
        j.kind = LinkKind::Playlist;
        let a = strs(&build_args(&j, &tools()));
        assert!(a.contains(&"--yes-playlist".to_string()));
        assert!(!a.contains(&"--no-playlist".to_string()));
    }

    #[test]
    fn cookies_flag() {
        let d = PathBuf::from("out");
        let mut j = job(&d);
        j.cookies_from = Some(Browser::Firefox);
        let a = strs(&build_args(&j, &tools()));
        let p = a
            .iter()
            .position(|s| s == "--cookies-from-browser")
            .unwrap();
        assert_eq!(a[p + 1], "firefox");
    }

    #[test]
    fn numbering_continues_from_folder() {
        let dir = std::env::temp_dir().join(format!("umd-num-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "001.mp4",
            "008.mp4",
            "009 - Title.mp3",
            "010.mp4.part",
            "2024 notes.txt",
            "12.mp4",
        ] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        assert_eq!(highest_existing_number(&dir), 9);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(highest_existing_number(&dir), 0);
        assert_eq!(pad_width(999), 3);
        assert_eq!(pad_width(1000), 4);
    }
}
