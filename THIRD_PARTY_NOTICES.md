# Third-party notices

UnkiMediaDownloader is MIT-licensed (see `LICENSE`). It uses the following
independent programs. They are separate
executables started as child processes; they are not linked into the app.

| Program | Where it comes from | License |
| --- | --- | --- |
| yt-dlp | https://github.com/yt-dlp/yt-dlp | The Unlicense (public domain) |
| FFmpeg / FFprobe (win64 GPL build) | https://github.com/yt-dlp/FFmpeg-Builds | GPL-3.0-or-later |
| Deno | https://github.com/denoland/deno | MIT |

This repository distributes source code, not an installer or a bundle of these
programs. Managed tools are downloaded from their official GitHub releases and
must match the exact release asset's SHA-256 digest before they are executed.

**FFmpeg source code.** The FFmpeg binaries are unmodified builds by the
yt-dlp project. The corresponding source code and build scripts are available
from https://github.com/yt-dlp/FFmpeg-Builds and https://ffmpeg.org/download.html.
The GPL-3.0 text: https://www.gnu.org/licenses/gpl-3.0.html.

## Libraries compiled into the app

The app is built with [Tauri](https://tauri.app) (MIT OR Apache-2.0) and these
Rust crates, all under permissive licenses (MIT, Apache-2.0, BSD or Unicode):
tauri-plugin-dialog, tauri-plugin-opener, tauri-plugin-single-instance, tokio,
tokio-util, serde, serde_json, regex, url, reqwest, rustls, futures-util, sha2,
zip, directories, windows-sys, libc, and their dependencies. The UI uses
`@tauri-apps/api` (MIT OR Apache-2.0).

A full list of crate licenses can be generated with
`cargo about generate` or `cargo license` in `src-tauri/`.

On Windows the app requires the Microsoft Edge WebView2 Evergreen Runtime.
Install it separately if it is not already present; this project has no installer
bootstrapper.

---

Use the app only for content you have the right to download. The authors of
UnkiMediaDownloader are not affiliated with YouTube, Instagram or TikTok.
