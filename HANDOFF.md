# HANDOFF — next development steps

## Session checklist

Read AGENTS.md, PLAN.md, PROGRESS.md and this file before changing the project. Keep the application a Windows desktop app; Netlify serves only a launch notice. Record executed checks and commit each completed milestone. Preserve copyright notices and never commit credentials.

## Current work

The existing public repository is https://github.com/UnkiSoftware/UnkiMediaDownloader. Its original main commit contained only LICENSE. The local source folder has been attached to that history without replacing it. The public name and visibility are unchanged.

The description and 15 relevant topics were updated through the GitHub API on 2026-12-06 and read back successfully. README, package metadata and the launch notice now describe the Windows app, supported links, source-build requirements and unverified runtime behavior. There are no published releases. Source ZIP links are labeled as source, not executable downloads.

Local Windows Rust checks passed (63 tests, fmt, strict Clippy), as did TypeScript and Vite checks. See PROGRESS.md for commands and environment limitations. These checks do not establish desktop runtime readiness.

## Next verification milestone

1. Source publication ba630bd and rendered README were verified. Inspect the pending Windows desktop checks run https://github.com/UnkiSoftware/UnkiMediaDownloader/actions/runs/47700372552; frontend steps had passed at the last check, but no final conclusion was available.
2. Inspect any failed workflow step and preserve its real error in PROGRESS.md. Fix and rerun as needed.
3. Complete the Windows launcher, WebView2 and download acceptance gates in PLAN.md using media the tester may download.
4. Add a prominent executable download only after a real, tested release exists. Do not introduce release packaging without a separate project decision.

Git operations use the existing GitHub credential manager. Do not put access tokens in scripts, URLs, logs or documentation. Use the authenticated account's real identity for commits; do not rewrite existing authorship.

## Local checks

- Frontend: npm ci, npm run typecheck, npm run build.
- Rust: cargo fmt --manifest-path src-tauri/Cargo.toml --check; cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings; cargo test --manifest-path src-tauri/Cargo.toml --locked.
- Launcher: UnkiMediaDownloader.bat, with optional rebuild, dev or help.

In the current shell, npm's cmd.exe lifecycle cannot resolve node. The verified workaround was npm ci --ignore-scripts, node node_modules/esbuild/install.js, node node_modules/typescript/bin/tsc --noEmit and node node_modules/vite/bin/vite.js build. This is an environment workaround, not a change to the project's build scripts.

Managed tool downloads must keep exact-asset SHA-256 verification and checked cached generations. Media output stays in private staging until non-replacing publication. The unused browser simulator has been removed. Recovery provenance and the local task brief remain ignored local files.
