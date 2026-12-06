# AGENTS.md

Desktop app (Tauri v2) for Windows 10/11. Netlify serves only the desktop launch notice; never turn the project into a website.

## Every session — read first, then resume
1. `AGENTS.md` (this file), `PLAN.md` (roadmap, acceptance gates), `PROGRESS.md` (verified results), `HANDOFF.md` (exact next step).
2. Continue unfinished work from `HANDOFF.md`; do not restart or redo completed milestones.
3. Never claim a check passed unless you ran it (or a CI run exists); record real results in `PROGRESS.md`. After each milestone update `PROGRESS.md`, `PLAN.md`, `HANDOFF.md` and commit. Never commit credentials.

## Layout
- `src-tauri/src/` — all logic in Rust: `link_parser.rs` (spec §5), `ytdlp_args.rs` (§6, pure), `runner.rs` (spawn/parse/kill), `queue.rs` (semaphore, retries, pause on disk error, events), `deps.rs` (§7), `settings.rs`, `errors.rs`, `commands.rs`, `main.rs`.
- `src/` — UI, a thin view (Vite root; builds to `dist/`). It invokes commands and renders events (`batch:started`, `job:update` sends the whole row, `log:line`, `batch:finished`, `batch:paused`, `deps:progress`, `deps:status`, `app:close-requested`).
  - `main.ts` — state, rendering, wiring. `api.ts` — the only Tauri import. The hosted notice never starts the desktop bridge.
  - `types.ts` — TS mirrors of the serde types. Keep in sync with Rust.
  - `vlist.ts` — fixed-row-height virtual list for the log.
  - `i18n/` — `en.json`, `ru.json`, `index.ts` (`t(key, params)`, plural objects `{one,few,many,other}`, `data-i18n*` attributes for static markup).
- `.github/workflows/ci.yml` — Windows checks (`windows-latest`, `workflow_dispatch`), including the root BAT and real WebView2; no release packaging (the old `release.yml` was removed on purpose).
- `docs/` — architecture and wireframe images.
- `UnkiMediaDownloader.bat` and `scripts/launch.ps1` — root Windows entry point and implementation. The launcher checks source and lockfile fingerprints, checks prerequisites on rebuild, and waits for the desktop UI to acknowledge startup. Keep the BAT in CRLF (`.gitattributes` enforces it).

## Conventions / decisions
- The project language is English: code, comments, docs and the default UI language (`en`). Russian is only an optional UI translation.
- Paths stay `OsString`/`PathBuf` end to end (Unicode folders). In the UI they are plain strings.
- Tauri v2 command arguments are camelCase from JS (`resume_batch` → `{ outDir }`); struct fields inside stay snake_case.
- `ParsedLink` has an extra `kind` (video/playlist/photo/short) and `ParseResult` an extra `duplicates` count.
- Playlists are expanded with `--flat-playlist` before the batch so each entry is its own row.
- UI rows are keyed by job `number` (stable across *Retry failed*, which starts a new batch with new `index`es). `log:line` carries only `index`, mapped to `number` per batch.
- The UI sends `naming` as `original` / `numbered`; `commands::start_batch` upgrades to `NumberedTitle` from the saved `number_with_title` setting.
- Every settings change is saved immediately with `save_settings` (no Save button).
- Error messages have an `error_key` for i18n (`errors.<key>` full text, `errors_short.<key>` for the row); English fallback text lives in `errors.rs`. Plain-string command errors are mapped in `BACKEND_ERRORS` in `main.ts`.
- Any new i18n key must be added to both `en.json` and `ru.json`.
- Tool generations in app data are staged, verified, and published as complete sets. Jobs stage media privately and never replace an existing destination file.
- Do not treat an ordinary web build, mock, or Windows compilation alone as desktop verification.
- `deps.rs` rule: never execute a downloaded file unless its exact release asset has a valid SHA-256 digest that matched; cached tools run only if the generation's `verified.json` hashes still match. Old generations are pruned best-effort (active + newest verified previous kept).
- Linux can run fmt/clippy/test (needs GTK/WebKitGTK dev packages); only Windows can verify the launcher, Job Object code and the desktop UI.
