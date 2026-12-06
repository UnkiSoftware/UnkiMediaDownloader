# UnkiMediaDownloader — video and audio downloader for Windows

A free, open-source desktop downloader for YouTube videos and Shorts, TikTok videos and Instagram Reels and posts. Built with Rust and Tauri for Windows 10 and 11, with no ads. Paste links or a conversation containing links, choose MP4 video or MP3 audio, and manage downloads in one window.

**Development status:** the download workflow is implemented, but real Windows downloads and conversions still need end-to-end verification. See [test results and known limitations](PROGRESS.md). Only download content you have permission to save.

## Download and startup

**Source code is available; a ready-to-run Windows release is not available yet.** [Browse the source](https://github.com/UnkiSoftware/UnkiMediaDownloader) or [download the source ZIP](https://github.com/UnkiSoftware/UnkiMediaDownloader/archive/refs/heads/main.zip). The ZIP requires the build tools below; it is not an installer.

To build locally, follow [Building from source](#building-from-source), then double-click `UnkiMediaDownloader.bat` in the project folder. The hosted page only explains how to launch the desktop app; it does not download media in your browser.

## Features

- Extract supported links from pasted messages, notes or lists. Remove duplicate media links and common tracking parameters.
- Queue multiple videos, with up to five downloads at once and a separate progress row for each item.
- Choose MP4 video or MP3 audio, a quality setting and an output folder.
- Keep original titles or use numbered filenames, with an optional title after the number.
- Expand YouTube playlists into individual jobs and retry failed items.
- Use the English interface or switch to Russian in Settings.

These features are present in the source. Unit tests cover link parsing, argument generation and file publication; they do not prove that every platform currently allows downloads. No size or speed benchmark is available.

## How to use it

1. Choose your output folder, format, quality and filename style.
2. Paste one or more links, or text containing links. Check the detected link counts.
3. Click **Download** to follow progress. Use **Stop** to cancel or **Retry failed** to retry unsuccessful items.

You do not need to clean up a conversation before pasting it. For example:

```text
Alex, 10:30: Save this for later: https://youtu.be/dQw4w9WgXcQ
Sam, 10:32: Same link: https://www.youtube.com/watch?v=dQw4w9WgXcQ
Alex, 10:33: Thanks!
```

The parser keeps one YouTube link and counts the second as a duplicate. This illustrates link recognition, not a verified download of that video.

## Supported links and limitations

| Platform | Recognized URL types | Limitations |
| --- | --- | --- |
| YouTube | Videos, Shorts, live/embed links, `youtu.be`, explicit playlists | Channel pages are ignored. A video URL with a playlist parameter queues that video only. |
| Instagram | Posts, Reels and TV links | Profile pages and Stories are ignored. Some media may require login. |
| TikTok | Video URLs and short sharing links | Photo slideshows are recognized but skipped. Short links must resolve before downloading. |

URL recognition has unit tests. Live download compatibility remains unverified in the recorded desktop checks. Availability depends on the source platform, account permissions and yt-dlp support. Quality choices cannot exceed what the source provides. Queue state is not saved when the app closes.

## Building from source

Target platform: **64-bit Windows 10 or 11**. Install these prerequisites before running the launcher:

- Node.js 22 or newer.
- Rust 1.88 or newer with the `x86_64-pc-windows-msvc` toolchain.
- Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK.
- Microsoft Edge WebView2 Evergreen Runtime.

From the project folder, run:

```powershell
.\UnkiMediaDownloader.bat
```

The launcher installs locked npm dependencies and builds the executable on first use. Later launches reuse the build unless source files or lockfiles have changed. Use `rebuild` to force a rebuild, `dev` for development mode or `help` to see the launcher options.

First-time tool setup needs internet access to GitHub to obtain yt-dlp, FFmpeg and Deno. Managed downloads require a matching release-asset SHA-256 digest before execution. Cached managed tools are checked against their installation manifest before use.

Developer checks:

```powershell
npm ci
npm run typecheck
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

A frontend build is not a desktop test. The [Windows workflow](.github/workflows/ci.yml) also checks the launcher and WebView2. See [PROGRESS.md](PROGRESS.md) for checks actually run and [PLAN.md](PLAN.md) for the remaining desktop acceptance gates.

## Contributing

For a bug report, include the Windows version, steps to reproduce, expected behavior and the error message. Remove cookies, private URLs and personal paths from shared logs. For code changes, read [AGENTS.md](AGENTS.md), run the relevant checks above and describe how you tested the change.

## License and credits

Maintained by [UnkiSoftware](https://github.com/UnkiSoftware). Licensed under the [MIT License](LICENSE); copyright notices for UnkiSoftware and raundli are preserved.

UnkiMediaDownloader uses yt-dlp, FFmpeg and Deno. Their licenses and notices are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
