# PLAN — roadmap and acceptance criteria

UnkiMediaDownloader is a Windows 10/11 desktop application built with Rust, Tauri and TypeScript. Netlify serves only a desktop launch notice. Verified results belong in PROGRESS.md; next actions belong in HANDOFF.md.

## Completed work

- Application source: supported-link parsing, yt-dlp arguments, process handling, concurrent queue, private output staging, settings, managed tools, UI and Windows launcher.
- Recovery stabilization (2026-11-23): reconciled tool management, fixed generation cleanup and failed-update status, passed Linux frontend and Rust checks.
- Source cleanup (2026-12-06): removed the unused browser simulator; preserved tool integrity and non-replacing file publication; checked the Rust code on Windows.
- Discovery presentation (2026-12-06): clear README and launch-notice metadata, source and maintainer links, GitHub description and topics. Publication verification is recorded in PROGRESS.md.

## Current evidence

| Area | Verified | Still needed |
| --- | --- | --- |
| Link parsing, argument construction, error mapping and settings | Unit tests on Linux and Windows | Real source-platform downloads |
| Tool integrity and generation cleanup | Unit tests on Linux and Windows | First-run installation, offline restart and failed update in the app |
| Output staging and publication | Unit tests, including parallel publication without replacing files | Runtime disk errors and cancellation |
| Windows process handling and commands | Windows compilation and strict Clippy | Process-tree cancellation in a running app |
| TypeScript UI and hosted notice | Typecheck and Vite build; static notice assertions | Interactive WebView2 verification |
| Root BAT and PowerShell launcher | Source reviewed; BAT CRLF checked | Startup, rebuild, reuse and single-instance behavior |
| GitHub presence | Public repository, description/topics read back through API; source published, rendered README checked and source ZIP HTTP 200 | Final Windows CI result; search visibility is not guaranteed |

## Desktop acceptance gates

1. Windows desktop checks workflow passes on windows-latest. Compilation alone is not desktop sign-off.
2. Root BAT works from a Unicode path on a clean Windows machine: first build, rebuild after source/lock changes, reuse when unchanged, focus existing window and clear prerequisite errors.
3. Managed tools install, restart offline from verified cache, reject tampered cache and preserve a working generation after an update failure.
4. Permitted public YouTube, Instagram and TikTok media downloads to MP4 and MP3. Check naming, numbering, playlist order/deduplication, progress and retries. Handle restricted content without exposing cookies.
5. Cancellation works during download and conversion. Check disk-full pause/resume, changed output folder, permission errors, large concurrent batches, network loss and unexpected subprocess exits. Existing files must not be replaced.
6. Folder picker, Explorer actions, language switch, window controls and close confirmation work in WebView2.

All six gates remain open until execution evidence closes them.

## Remaining maintenance decisions

- GitHub API calls for managed tool downloads are unauthenticated and can be rate-limited on shared runner IPs.
- Manual updates download FFmpeg again because its rolling release has no version comparison here.
- Queue state does not persist across restarts, by design.
- Release packaging is disabled. The removed release workflow must not be restored without a separate project decision.

The repository name, public visibility and existing commit history are preserved. Do not add unsupported size, speed, compatibility or privacy claims. A source ZIP is not a ready-to-run application.
