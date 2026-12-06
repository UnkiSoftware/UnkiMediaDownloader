# PROGRESS — verified results

Last updated: 2026-12-06.

## Current status

The source builds and passes its recorded checks on Windows. Desktop startup, WebView2 interaction, live downloads and conversions still require runtime verification. Do not describe the application as production-ready.

The public repository is https://github.com/UnkiSoftware/UnkiMediaDownloader. Its existing initial commit was preserved when attaching this source folder to Git. There are no published releases; the README labels its ZIP link as source requiring a build.

## Search presentation — 2026-12-06

The following GitHub settings were applied through the authenticated REST API and read back successfully. The name and public visibility were preserved.

Description:

> Free, open-source Windows downloader for YouTube, TikTok and Instagram. Save MP4 video or MP3 audio from batches of links. No ads. In development.

Topics: ad-free, batch-downloader, desktop-app, instagram-downloader, media-downloader, mp3-downloader, mp4-downloader, rust, tauri, tiktok-downloader, video-downloader, windows, youtube-downloader, youtube-shorts, yt-dlp.

README now describes supported URL types, formats, batch processing, limitations, source-build requirements and the maintainer. Package metadata links to the repository. The hosted page remains a desktop launch notice, with a descriptive title, Open Graph metadata and content visible without JavaScript. Desktop initialization hides that notice before creating the bridge. No unverified screenshots, executable download links, benchmarks or ranking claims were added.

Removed the unused browser simulator after checking references. Added ignore rules for environment files, private keys, cookie exports, CI logs, the local task brief and recovery provenance. Operational development documentation remains in the project. Preserved both UnkiSoftware and raundli copyright notices. Corrected obsolete installer/bundled-tool claims in third-party notices and removed source comments pointing to an unavailable specification.

## Windows checks — 2026-12-06

Environment: Windows, Node 22.22.3, Rust/Cargo 1.100.0.

| Check | Result |
| --- | --- |
| cargo fmt --manifest-path src-tauri/Cargo.toml --check | PASS |
| cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings | PASS, no warnings |
| cargo test --manifest-path src-tauri/Cargo.toml --locked | PASS: 63 passed, 0 failed |
| node node_modules/typescript/bin/tsc --noEmit | PASS |
| node node_modules/vite/bin/vite.js build | PASS |
| npm audit --omit=dev | PASS: 0 vulnerabilities |
| Local assertions: README relative links, built notice visibility/metadata, hidden desktop UI, bridge guard, simulator removal | PASS before publication preparation |
| Root BAT line endings | Snapshot contained LF; converted line endings only to CRLF and repeated assertion passed |

Rust and frontend checks were repeated successfully after adding repository and package metadata. Source review covered link validation/deduplication, process argument construction, Windows process cleanup, private output staging, non-replacing publication, tool digest validation and UI escaping. These checks do not prove authoring provenance or replace runtime tests.

### Local environment issue

Initial npm run typecheck failed because the existing node_modules was incomplete. Two npm ci attempts failed because cmd.exe could not resolve node in lifecycle scripts, including with the Node directory prepended to PATH. The working sequence was npm ci --ignore-scripts, then node node_modules/esbuild/install.js, followed by the direct TypeScript and Vite commands above. No dependency versions or build scripts were changed to work around the environment.

### Publication checks

The existing repository initially contained only LICENSE, had no description/topics and returned an empty releases list. Metadata updates were verified through the GitHub API.

Published source commit: [ba630bd](https://github.com/UnkiSoftware/UnkiMediaDownloader/commit/ba630bdae3efacee13e4d6e749b10394c520dde0). Push to main succeeded, preserving initial commit 4038e49. GitHub-rendered README HTML contains the descriptive title and source-only release status, and its decoded source matches the local README. The source ZIP link returned HTTP 200. Repository metadata was fetched again after publication and matches the description/topics above; visibility is still public. The working tree was clean after the source push.

[Windows desktop checks run 47700372552](https://github.com/UnkiSoftware/UnkiMediaDownloader/actions/runs/47700372552) started automatically. At the recorded check, npm installation, production audit, TypeScript and frontend build had passed; Rust and desktop checks had not completed. This is a pending CI result, not a passing workflow. No deployed Netlify URL or search ranking was verified.

The staged publication scan passed for 42 text files: no matches for selected token/private-key patterns or development-tool branding. README relative links, JSON parsing, the built launch notice, BAT CRLF and git diff --cached --check also passed. Build outputs, dependencies, the local task brief and recovery provenance are excluded. This pattern scan is not a guarantee that every possible secret format can be detected. Existing credential-manager authentication is used without storing credentials in repository files or remote URLs.

## Historical verification — 2026-11-23

On Linux x86_64 (Ubuntu 24.04, Node 22.23, Rust 1.100.0 with GTK/WebKit development headers), npm ci, production npm audit, TypeScript, Vite, rustfmt, Clippy and all 63 Rust tests passed. Formatting and two Clippy findings were fixed before the passing runs. Windows cross-compilation was blocked by missing lib.exe in that environment; the later native Windows compilation above supersedes that limitation.

The recovery review retained exact GitHub-asset SHA-256 verification, guarded ZIP extraction, checked cache manifests and atomic generation publication. It added stale-generation pruning, failed-update progress reset and tested asset URL validation. A read-only GitHub release API check confirmed the expected Windows assets and SHA-256 fields for yt-dlp, FFmpeg-Builds and Deno at that time. The stale release workflow was removed because packaging is disabled.

## Remaining runtime and maintenance work

- Run and inspect the GitHub Windows desktop workflow; local compilation alone does not close this gate.
- Verify BAT startup/rebuild/reuse, WebView2 controls and managed-tool installation on Windows.
- Verify permitted downloads, MP4/MP3 conversion, cancellation, retry and disk-error recovery.
- Shared CI IPs may encounter GitHub's unauthenticated API rate limit during managed-tool downloads.
- Manual tool updates download FFmpeg again; queue state does not persist across restarts by design.
