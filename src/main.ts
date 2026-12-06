// UnkiMediaDownloader UI: a thin view over the Rust core.
// It invokes commands and draws events; all download logic lives in src-tauri.

import "./styles.css";
import { createBridge, isTauri, type Bridge } from "./api";
import { has, setLanguage, t, translateStatic } from "./i18n";
import { VirtualList } from "./vlist";
import {
  FINAL_STATES,
  type BatchFinished,
  type BatchPaused,
  type BatchStarted,
  type Browser,
  type DepsProgress,
  type DepsStatus,
  type DownloadOptions,
  type Format,
  type JobView,
  type Language,
  type LogLine,
  type ParseResult,
  type Platform,
  type Quality,
  type Settings,
} from "./types";

const ROW_HEIGHT = 56;
const MAX_LINES_PER_ROW = 400;
const MAX_FULL_LOG = 5000;
const QUALITIES: Quality[] = ["best", "2160", "1440", "1080", "720", "480", "360"];
const PLATFORM_ABBR: Record<Platform, string> = { youtube: "YT", instagram: "IG", tiktok: "TT" };

/** English error strings returned by Rust commands → i18n keys. */
const BACKEND_ERRORS: Record<string, string> = {
  "A batch is already running": "backend.already_running",
  "No supported links found": "backend.no_links",
  "Nothing to retry": "backend.nothing_to_retry",
  "Tools are not ready yet": "backend.tools_not_ready",
  "Wait until the downloads finish": "backend.wait_downloads",
  "Paste at most 4 MiB of text at a time": "backend.paste_limit",
  "A batch can contain at most 5000 links": "backend.batch_limit",
  "A batch can contain at most 5000 items": "backend.batch_limit",
  "No paused batch": "backend.no_paused_batch",
  "File or folder not found": "backend.path_missing",
  "Downloads are still stopping. Wait a moment and try closing again.": "backend.quit_wait",
  "Can't write to the folder. Pick another folder": "errors.disk_write",
};

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const ESC: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ESC[c]);

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

let api: Bridge;
let settings: Settings;
let deps: DepsStatus = { ready: false, busy: true, error: null, error_detail: null, tools: [] };
let depsProgress: DepsProgress | null = null;
let showReadyUntil = 0;
let parsed: ParseResult | null = null;
let updatingTools = false;

const ui = {
  mode: "paste" as "paste" | "log",
  view: "rows" as "rows" | "full",
  /** A batch is running in Rust (batch:started … batch:finished). */
  running: false,
  /** Download pressed, waiting for Rust to expand playlists and start. */
  starting: false,
  preparing: false,
  stopping: false,
  stopped: false,
  pendingRetry: false,
  paused: null as BatchPaused | null,
  follow: true,
};

/** Rows shown in the log, ordered by number. Retries replace rows in place. */
let rows: JobView[] = [];
const rowPos = new Map<number, number>();
/** `index` of the current batch → row `number` (log lines only carry the index). */
let indexToNumber = new Map<number, number>();
const rowLogs = new Map<number, string[]>();
let fullLog: string[] = [];
let pad = 3;
let batchOutDir = "";
let detailNumber: number | null = null;

let list: VirtualList<JobView>;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function backendError(e: unknown): string {
  const msg = typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
  const key = BACKEND_ERRORS[msg];
  return key ? t(key) : msg;
}

let toastTimer = 0;
function toast(text: string, tone: "err" | "ok" = "err") {
  const el = $("toast");
  el.textContent = text;
  el.className = `toast ${tone}`;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (el.hidden = true), 4200);
}

function frameThrottle(fn: () => void) {
  let id = 0;
  return () => {
    if (id) return;
    id = requestAnimationFrame(() => {
      id = 0;
      fn();
    });
  };
}

function shortUrl(url: string) {
  try {
    const u = new URL(url);
    return (u.hostname.replace(/^www\./, "") + u.pathname + u.search).replace(/\/$/, "");
  } catch {
    return url;
  }
}

const numberStr = (n: number) => String(n).padStart(pad, "0");

function errorShort(j: JobView) {
  if (j.error_key && has(`errors_short.${j.error_key}`)) return t(`errors_short.${j.error_key}`);
  return j.error ?? "";
}

function errorLong(j: JobView) {
  if (j.error_key && has(`errors.${j.error_key}`)) return t(`errors.${j.error_key}`);
  return j.error ?? "";
}

function prettySpeed(s: string) {
  return s.replace(/^([\d.]+)\s*/, (_, n: string) => `${Number(n).toFixed(1)} `);
}

function prettyEta(s: string) {
  return s.replace(/^00:(\d\d:\d\d)$/, "$1").replace(/^0(\d:)/, "$1");
}

function statusOf(j: JobView): { text: string; tone: string } {
  switch (j.state) {
    case "downloading": {
      const parts = [
        j.percent != null ? `${Math.floor(j.percent)}%` : "",
        j.speed ? prettySpeed(j.speed) : "",
        j.eta ? prettyEta(j.eta) : "",
      ].filter(Boolean);
      return { text: parts.join(" · ") || t("state.downloading"), tone: "" };
    }
    case "fetching":
      return j.error_key
        ? { text: t(`errors_short.${j.error_key}`), tone: "warn" }
        : { text: t("state.fetching"), tone: "muted" };
    case "failed":
      return { text: `${t("state.failed")}: ${errorShort(j)}`, tone: "err" };
    case "skipped":
      return { text: `${t("state.skipped")}: ${errorShort(j)}`, tone: "warn" };
    case "done":
      return { text: t("state.done"), tone: "ok" };
    case "queued":
    case "cancelled":
      return { text: t(`state.${j.state}`), tone: "muted" };
    default:
      return { text: t(`state.${j.state}`), tone: "" };
  }
}

function barPercent(j: JobView) {
  switch (j.state) {
    case "done":
    case "failed":
    case "skipped":
    case "merging":
    case "converting":
      return 100;
    case "downloading":
    case "cancelled":
      return Math.max(0, Math.min(100, j.percent ?? 0));
    default:
      return 0;
  }
}

function renderRow(j: JobView) {
  const { text, tone } = statusOf(j);
  const title = j.title || shortUrl(j.url);
  return `<div class="row s-${j.state}" data-n="${j.number}" style="height:${ROW_HEIGHT}px">
  <div class="row-top">
    <span class="plat p-${j.platform}">${PLATFORM_ABBR[j.platform]}</span>
    <span class="row-title"><span class="num">${numberStr(j.number)}</span> · ${esc(title)}</span>
    <span class="row-status ${tone}" title="${esc(j.state === "failed" ? errorLong(j) : text)}">${esc(text)}</span>
  </div>
  <div class="bar"><i style="width:${barPercent(j)}%"></i></div>
</div>`;
}

function counts() {
  const c = { done: 0, failed: 0, skipped: 0, cancelled: 0, left: 0 };
  for (const r of rows) {
    if (r.state === "done") c.done++;
    else if (r.state === "failed") c.failed++;
    else if (r.state === "skipped") c.skipped++;
    else if (r.state === "cancelled") c.cancelled++;
    else c.left++;
  }
  return c;
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function renderAll() {
  translateStatic(document);
  renderControls();
  renderFound();
  renderDeps();
  renderPanel();
  list?.refresh();
  if (detailNumber != null) renderDetail();
  if ($<HTMLDialogElement>("settings-dlg").open) renderSettings();
}

function renderControls() {
  const locked = ui.running || ui.starting;
  const q = $<HTMLSelectElement>("quality");
  q.innerHTML = QUALITIES.map(
    (v) => `<option value="${v}">${v === "best" ? esc(t("bar.best")) : v === "2160" ? "2160p (4K)" : `${v}p`}</option>`,
  ).join("");
  q.value = settings.quality;
  q.disabled = locked || settings.format === "mp3";
  $("quality-wrap").title = settings.format === "mp3" ? t("bar.mp3_quality") : "";
  setSeg("format-seg", settings.format, locked);
  setSeg("naming-seg", settings.naming === "original" ? "original" : "numbered", locked);
  $("out-dir-text").textContent = `\u2066${settings.out_dir}\u2069`;
  $("out-dir").title = `${t("bar.open_folder_hint")}: ${settings.out_dir}`;
  $<HTMLButtonElement>("change-folder").disabled = locked;
  renderGo();
}

function setSeg(id: string, value: string, disabled = false) {
  $(id)
    .querySelectorAll<HTMLButtonElement>("button[data-value]")
    .forEach((b) => {
      const on = b.dataset.value === value;
      b.classList.toggle("on", on);
      b.setAttribute("aria-checked", String(on));
      b.disabled = disabled;
    });
}

function renderGo() {
  const go = $<HTMLButtonElement>("go");
  const label = $("go-label");
  const sub = $("go-sub");
  go.classList.remove("is-stop", "is-new", "is-wait");
  if (ui.running || ui.preparing) {
    go.classList.add("is-stop");
    label.textContent = ui.stopping ? t("bar.stopping") : t("bar.stop");
    sub.textContent = "";
    go.disabled = ui.stopping;
  } else if (ui.starting) {
    go.classList.add("is-wait");
    label.textContent = t("bar.download");
    sub.textContent = t("log.starting");
    go.disabled = true;
  } else if (ui.mode === "log") {
    go.classList.add("is-new");
    label.textContent = t("bar.new_list");
    sub.textContent = "";
    go.disabled = false;
  } else {
    const n = parsed?.links.length ?? 0;
    label.textContent = t("bar.download");
    sub.textContent = !deps.ready
      ? t("bar.tools_not_ready")
      : n
        ? `${t("bar.links_ready", { count: n })} · ${t("bar.shortcut")}`
        : t("bar.no_links");
    go.disabled = !deps.ready || n === 0;
  }
}

function renderFound() {
  const el = $("found");
  const p = parsed;
  if (!p || p.links.length === 0) {
    const extra = p && p.ignored ? ` · ${t("paste.ignored", { count: p.ignored })}` : "";
    el.innerHTML = `<span class="muted">${esc(t("paste.nothing") + extra)}</span>`;
    return;
  }
  const c = (k: Platform) => p.counts[k] ?? 0;
  const playlists = p.links.filter((l) => l.kind === "playlist").length;
  const parts = [
    `<strong>${esc(t("paste.found", { count: p.links.length }))}</strong>`,
    ...(["youtube", "instagram", "tiktok"] as Platform[]).map(
      (k) => `<span class="${c(k) ? "" : "muted"}">${t(`platform.${k}`)} ${c(k)}</span>`,
    ),
  ];
  const extras = [
    playlists ? t("paste.playlists", { count: playlists }) : "",
    p.duplicates ? t("paste.duplicates", { count: p.duplicates }) : "",
    p.ignored ? t("paste.ignored", { count: p.ignored }) : "",
  ].filter(Boolean);
  el.innerHTML =
    parts.join(" · ") + (extras.length ? ` <span class="muted">(${esc(extras.join(", "))})</span>` : "");
}

function renderDeps() {
  const chip = $("deps-chip");
  const p = depsProgress;
  let text = "";
  let tone = "";
  if (deps.error && !deps.busy) {
    text = t("deps.failed");
    tone = "err";
  } else if (p && p.state !== "ready" && p.state !== "error") {
    const percent = p.percent != null && p.state === "downloading" ? `${Math.round(p.percent)}%` : "";
    text = t(`deps.${p.state}`, { name: p.name, percent }).trim();
    tone = "busy";
  } else if (deps.busy) {
    text = t("deps.setting_up");
    tone = "busy";
  } else if (showReadyUntil > Date.now()) {
    text = t("deps.ready");
    tone = "ok";
  }
  chip.hidden = !text;
  chip.className = `chip ${tone}`;
  chip.innerHTML = `${tone === "busy" ? '<span class="spinner"></span>' : '<span class="dot"></span>'}${esc(text)}`;

  const banner = $("deps-banner");
  if (deps.error && !deps.busy) {
    banner.className = "banner err";
    banner.innerHTML = `<div><strong>${esc(t("deps.error_title"))}</strong><p>${esc(
      has(`deps.${deps.error}`) ? t(`deps.${deps.error}`) : deps.error,
    )}</p>${deps.error_detail ? `<p class="detail">${esc(deps.error_detail)}</p>` : ""}</div>
    <button class="btn" id="deps-retry">${esc(t("deps.retry"))}</button>`;
    banner.hidden = false;
  } else if (deps.busy && p?.state === "downloading") {
    banner.className = "banner info";
    banner.innerHTML = `<span class="spinner"></span><p>${esc(t("deps.first_launch"))}</p>`;
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }
}

function renderPanel() {
  const log = ui.mode === "log";
  $("paste-view").hidden = log;
  $("log-view").hidden = !log;
  if (!log) return;

  $("log-title").textContent = ui.starting && !ui.running
    ? t("log.starting")
    : ui.running
      ? t("log.title")
      : ui.stopped
        ? t("log.stopped")
        : t("log.finished");
  $("log-spinner").hidden = !(ui.running || ui.starting);

  const full = ui.view === "full";
  $("rows").hidden = full;
  $("full-log").hidden = !full;
  $("toggle-full").textContent = full ? t("log.rows") : t("log.full");
  $("log-folder").hidden = !full || !isTauri;
  $("follow").hidden = full || ui.follow || !ui.running;
  if (full) renderFullLog();

  const paused = $("paused-banner");
  paused.hidden = !ui.paused;
  if (ui.paused) {
    $("paused-text").innerHTML = `<strong>${esc(t("paused.title"))}.</strong> ${esc(
      has(`errors.${ui.paused.error_key}`) ? t(`errors.${ui.paused.error_key}`) : ui.paused.error,
    )}`;
  }
  renderSummary();
}

const renderSummary = frameThrottle(() => {
  if (ui.mode !== "log") return;
  const c = counts();
  const parts = [
    `<span class="ok">${esc(t("log.done", { count: c.done }))}</span>`,
    `<span class="${c.failed ? "err" : ""}">${esc(t("log.failed", { count: c.failed }))}</span>`,
    c.skipped ? `<span class="warn">${esc(t("log.skipped", { count: c.skipped }))}</span>` : "",
    c.cancelled ? `<span>${esc(t("log.cancelled", { count: c.cancelled }))}</span>` : "",
    c.left ? `<span>${esc(t("log.left", { count: c.left }))}</span>` : "",
  ].filter(Boolean);
  $("summary").innerHTML = rows.length ? parts.join(" · ") : "";

  const total = rows.length;
  const progress = total
    ? rows.reduce((sum, r) => sum + (FINAL_STATES.has(r.state) ? 100 : barPercent(r)), 0) / total
    : 0;
  $("overall").style.width = `${ui.running || !total ? progress : 100}%`;
  $("overall").parentElement!.hidden = !ui.running;

  $("retry").hidden = ui.running || ui.starting || ui.pendingRetry || c.failed === 0;
  $("open-out").hidden = !batchOutDir || c.done === 0;
  $("back").hidden = ui.running || ui.starting;
});

const renderFullLog = frameThrottle(() => {
  if (ui.view !== "full" || ui.mode !== "log") return;
  const pre = $("full-log");
  const atBottom = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 24;
  pre.textContent = fullLog.length ? fullLog.join("\n") : t("log.empty_full");
  if (atBottom) pre.scrollTop = pre.scrollHeight;
});

function renderDetail() {
  if (detailNumber == null) return;
  const pos = rowPos.get(detailNumber);
  const j = pos != null ? rows[pos] : undefined;
  if (!j) return;
  const { text, tone } = statusOf(j);
  $("detail-title").innerHTML = `<span class="num">${numberStr(j.number)}</span> · ${esc(j.title || shortUrl(j.url))}`;
  $("detail-plat").textContent = t(`platform.${j.platform}`);
  $("detail-plat").className = `plat p-${j.platform}`;
  const status = $("detail-status");
  status.textContent = text;
  status.className = `row-status ${tone}`;
  $("detail-url").textContent = j.url;
  $("detail-file-row").hidden = !j.file_path;
  $("detail-file").textContent = j.file_path ?? "";
  $("detail-error-row").hidden = !j.error_key && !j.error;
  $("detail-error").textContent = errorLong(j);
  renderDetailOutput();
}

const renderDetailOutput = frameThrottle(() => {
  if (detailNumber == null) return;
  const pre = $("detail-output");
  const lines = rowLogs.get(detailNumber);
  const atBottom = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 24;
  pre.textContent = lines?.length ? lines.join("\n") : t("row.no_output");
  if (atBottom) pre.scrollTop = pre.scrollHeight;
});

function renderSettings() {
  setSeg("lang-seg", settings.language);
  setSeg("parallel-seg", String(settings.parallel));
  const cookies = $<HTMLSelectElement>("cookies");
  cookies.options[0].textContent = t("settings.cookies_off");
  cookies.value = settings.cookies_from ?? "";
  $<HTMLInputElement>("number-with-title").checked = settings.number_with_title;
  $<HTMLInputElement>("auto-update").checked = settings.auto_update_ytdlp;
  renderTools();
}

function renderTools() {
  const listEl = $("tools-list");
  listEl.innerHTML = deps.tools.length
    ? deps.tools
        .map(
          (tool) => `<li>
  <span class="tool-name">${esc(tool.name)}</span>
  <span class="tool-ver" title="${esc(tool.path ?? "")}">${esc(tool.version ?? "—")}</span>
  <span class="tag src-${tool.source}">${esc(t(`settings.source.${tool.source}`))}</span>
</li>`,
        )
        .join("")
    : `<li class="muted">${esc(deps.busy ? t("deps.setting_up") : "—")}</li>`;
  const btn = $<HTMLButtonElement>("update-tools");
  btn.textContent = updatingTools ? t("settings.updating") : t("settings.update_tools");
  btn.disabled = updatingTools || deps.busy || ui.running || ui.starting;
  btn.title = ui.running ? t("backend.wait_downloads") : "";
}

// ---------------------------------------------------------------------------
// Rows & logs
// ---------------------------------------------------------------------------

function clearRows() {
  rows = [];
  rowPos.clear();
  rowLogs.clear();
  fullLog = [];
  indexToNumber = new Map();
  list.setItems(rows);
}

function upsert(j: JobView) {
  const pos = rowPos.get(j.number);
  if (pos == null) {
    rowPos.set(j.number, rows.length);
    rows.push(j);
  } else {
    rows[pos] = j;
  }
}

function pushFull(line: string) {
  fullLog.push(line);
  if (fullLog.length > MAX_FULL_LOG + 500) fullLog = fullLog.slice(-MAX_FULL_LOG);
}

function followRow(number: number) {
  if (!ui.follow || ui.view !== "rows") return;
  const pos = rowPos.get(number);
  if (pos != null && !list.isIndexVisible(pos)) list.scrollToIndex(pos);
}

// ---------------------------------------------------------------------------
// Event handlers (Rust → UI)
// ---------------------------------------------------------------------------

function onBatchStarted(b: BatchStarted) {
  pad = b.pad;
  batchOutDir = b.out_dir;
  ui.running = true;
  ui.preparing = false;
  ui.paused = null;
  if (ui.pendingRetry) {
    ui.pendingRetry = false;
    indexToNumber = new Map();
    for (const j of b.jobs) {
      upsert(j);
      const lines = rowLogs.get(j.number) ?? [];
      lines.push("── retry ──");
      rowLogs.set(j.number, lines);
    }
    pushFull("── retry failed ──");
  } else {
    clearRows();
    for (const j of b.jobs) upsert(j);
  }
  for (const j of b.jobs) indexToNumber.set(j.index, j.number);
  ui.mode = "log";
  list.setItems(rows);
  if (ui.follow && rows.length) list.scrollToIndex(rowPos.get(b.jobs[0]?.number ?? 1) ?? 0);
  renderAll();
}

function onJobUpdate(j: JobView) {
  const prev = rowPos.get(j.number);
  const before = prev != null ? rows[prev].state : null;
  upsert(j);
  list.refresh();
  renderSummary();
  if (before !== j.state && (j.state === "fetching" || j.state === "downloading")) followRow(j.number);
  if (detailNumber === j.number) renderDetail();
}

function onLogLine(l: LogLine) {
  const number = indexToNumber.get(l.index);
  if (number == null) return;
  const text = l.stream === "stderr" ? `! ${l.text}` : l.text;
  let lines = rowLogs.get(number);
  if (!lines) rowLogs.set(number, (lines = []));
  lines.push(text);
  if (lines.length > MAX_LINES_PER_ROW + 50) lines.splice(0, lines.length - MAX_LINES_PER_ROW);
  pushFull(`[${numberStr(number)}] ${text}`);
  if (ui.view === "full") renderFullLog();
  if (detailNumber === number) renderDetailOutput();
}

function onBatchFinished(f: BatchFinished) {
  ui.running = false;
  ui.stopping = false;
  ui.paused = null;
  batchOutDir = f.out_dir;
  renderAll();
}

function onBatchPaused(p: BatchPaused) {
  ui.paused = p;
  renderPanel();
}

function onDepsProgress(p: DepsProgress) {
  depsProgress = p;
  renderDeps();
  if (p.state === "ready" && !deps.busy) {
    showReadyUntil = Date.now() + 2500;
    setTimeout(renderDeps, 2600);
  }
}

function onDepsStatus(s: DepsStatus) {
  const wasBusy = deps.busy;
  deps = s;
  if (!s.busy) depsProgress = null;
  if (wasBusy && !s.busy && s.ready) {
    showReadyUntil = Date.now() + 2500;
    setTimeout(renderDeps, 2600);
  }
  renderDeps();
  renderGo();
  if ($<HTMLDialogElement>("settings-dlg").open) renderTools();
}

// ---------------------------------------------------------------------------
// Actions (UI → Rust)
// ---------------------------------------------------------------------------

let saveChain: Promise<void> = Promise.resolve();
function updateSettings(patch: Partial<Settings>) {
  settings = { ...settings, ...patch };
  const snapshot = settings;
  if (patch.language) setLanguage(patch.language);
  renderAll();
  saveChain = saveChain.then(async () => {
    try {
      const saved = await api.invoke<Settings>("save_settings", { settings: snapshot });
      if (settings === snapshot) {
        settings = saved;
        renderControls();
      }
    } catch (e) {
      toast(backendError(e));
    }
  });
}

let parseSeq = 0;
let parseTimer = 0;
function scheduleParse() {
  clearTimeout(parseTimer);
  const seq = ++parseSeq;
  parsed = null;
  renderFound();
  renderGo();
  parseTimer = window.setTimeout(async () => {
    const text = $<HTMLTextAreaElement>("paste").value;
    try {
      const result = text.trim() ? await api.invoke<ParseResult>("parse_links", { text }) : null;
      if (seq !== parseSeq) return;
      parsed = result;
      renderFound();
      renderGo();
    } catch (e) {
      if (seq === parseSeq) toast(backendError(e));
    }
  }, 120);
}

async function parseNow() {
  clearTimeout(parseTimer);
  const seq = ++parseSeq;
  const text = $<HTMLTextAreaElement>("paste").value;
  const result = text.trim() ? await api.invoke<ParseResult>("parse_links", { text }) : null;
  if (seq === parseSeq) {
    parsed = result;
    renderFound();
    renderGo();
    return result;
  }
  return null;
}

async function startBatch() {
  if (ui.running || ui.starting || ui.mode !== "paste" || !deps.ready) return;
  ui.starting = true;
  ui.stopped = false;
  ui.stopping = false;
  renderControls();
  try {
    const current = await parseNow();
    if (!current?.links.length) return;
    await saveChain;
    ui.mode = "log";
    ui.view = "rows";
    ui.follow = true;
    ui.preparing = true;
    clearRows();
    renderAll();
    const opts: DownloadOptions = {
      quality: settings.quality,
      format: settings.format,
      naming: settings.naming === "original" ? "original" : "numbered",
      out_dir: settings.out_dir,
      parallel: settings.parallel,
      cookies_from: settings.cookies_from,
    };
    await api.invoke<number>("start_batch", { links: current.links, opts });
  } catch (e) {
    if (!ui.running) ui.mode = "paste";
    if (e !== "Batch cancelled") toast(backendError(e));
  } finally {
    ui.preparing = false;
    ui.starting = false;
    renderAll();
  }
}

async function stopBatch() {
  ui.stopping = true;
  ui.stopped = true;
  renderGo();
  try {
    await api.invoke("cancel_batch");
  } catch (e) {
    ui.stopping = false;
    ui.stopped = false;
    renderGo();
    toast(backendError(e));
  }
}

async function retryFailed() {
  if (ui.pendingRetry || ui.running || ui.starting) return;
  ui.pendingRetry = true;
  ui.stopped = false;
  ui.follow = true;
  ui.view = "rows";
  renderSummary();
  try {
    await saveChain;
    await api.invoke<number>("retry_failed");
  } catch (e) {
    ui.pendingRetry = false;
    toast(backendError(e));
  }
  renderAll();
}

function backToText(clear: boolean) {
  const ta = $<HTMLTextAreaElement>("paste");
  if (clear) {
    clearTimeout(parseTimer);
    ++parseSeq;
    ta.value = "";
    parsed = null;
  }
  ui.mode = "paste";
  renderAll();
  ta.focus();
}

async function pickFolder(): Promise<string | null> {
  try {
    return await api.invoke<string | null>("pick_folder", { current: settings.out_dir });
  } catch (e) {
    toast(backendError(e));
    return null;
  }
}

async function openPath(path: string) {
  try {
    await saveChain;
    await api.invoke("open_path", { path });
  } catch (e) {
    toast(backendError(e));
  }
}

function openDetail(number: number) {
  detailNumber = number;
  $("detail-copy").textContent = t("row.copy_link");
  renderDetail();
  const pre = $("detail-output");
  const dlg = $<HTMLDialogElement>("detail-dlg");
  if (!dlg.open) dlg.showModal();
  pre.scrollTop = pre.scrollHeight;
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

function bindControls() {
  // Window buttons (custom title bar; decorations are off).
  $("win-min").onclick = () => api.minimize().catch((e) => toast(backendError(e)));
  $("win-max").onclick = () => api.toggleMaximize().catch((e) => toast(backendError(e)));
  $("win-close").onclick = () => api.close().catch((e) => toast(backendError(e)));

  $<HTMLSelectElement>("quality").onchange = (e) =>
    updateSettings({ quality: (e.target as HTMLSelectElement).value as Quality });
  $("format-seg").onclick = (e) => {
    const v = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-value]")?.dataset.value;
    if (v) updateSettings({ format: v as Format });
  };
  $("naming-seg").onclick = (e) => {
    const v = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-value]")?.dataset.value;
    if (v) updateSettings({ naming: v === "original" ? "original" : "numbered" });
  };
  $("out-dir").onclick = () => openPath(settings.out_dir);
  $("change-folder").onclick = async () => {
    const dir = await pickFolder();
    if (dir) updateSettings({ out_dir: dir });
  };
  $("go").onclick = () => {
    if (ui.running || ui.preparing) void stopBatch();
    else if (ui.mode === "log") backToText(true);
    else void startBatch();
  };

  const ta = $<HTMLTextAreaElement>("paste");
  ta.addEventListener("input", scheduleParse);
  ta.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void startBatch();
    }
  });
  $("clear-text").onclick = () => backToText(true);

  // Deps banner retry (button is re-rendered, so delegate).
  $("deps-banner").addEventListener("click", async (e) => {
    if (!(e.target as HTMLElement).closest("#deps-retry")) return;
    deps = { ...deps, busy: true, error: null };
    renderDeps();
    try {
      onDepsStatus(await api.invoke<DepsStatus>("update_deps", { force: false }));
    } catch (err) {
      toast(backendError(err));
    }
  });
  $("deps-chip").onclick = () => openSettings();

  // Log panel.
  const rowsEl = $("rows");
  rowsEl.addEventListener("click", (e) => {
    const row = (e.target as HTMLElement).closest<HTMLElement>(".row[data-n]");
    if (row) openDetail(Number(row.dataset.n));
  });
  const stopFollow = () => {
    if (ui.running && ui.follow) {
      ui.follow = false;
      $("follow").hidden = false;
    }
  };
  rowsEl.addEventListener("wheel", stopFollow, { passive: true });
  rowsEl.addEventListener("touchmove", stopFollow, { passive: true });
  rowsEl.addEventListener("mousedown", (e) => {
    if (e.target === rowsEl) stopFollow();
  });
  $("follow").onclick = () => {
    ui.follow = true;
    $("follow").hidden = true;
    const first = rows.findIndex((r) => !FINAL_STATES.has(r.state) && r.state !== "queued");
    if (first >= 0) list.scrollToIndex(first);
  };
  $("toggle-full").onclick = () => {
    ui.view = ui.view === "full" ? "rows" : "full";
    renderPanel();
    if (ui.view === "full") {
      const pre = $("full-log");
      requestAnimationFrame(() => (pre.scrollTop = pre.scrollHeight));
    }
  };
  $("log-folder").onclick = () => api.invoke("open_log_folder").catch((e) => toast(backendError(e)));
  $("retry").onclick = () => void retryFailed();
  $("open-out").onclick = () => openPath(batchOutDir || settings.out_dir);
  $("back").onclick = () => backToText(false);

  // Paused after a disk error.
  $("paused-pick").onclick = async () => {
    const dir = await pickFolder();
    if (!dir) return;
    const paused = ui.paused;
    try {
      await api.invoke("resume_batch", { outDir: dir });
      updateSettings({ out_dir: dir });
      if (ui.paused === paused) ui.paused = null;
      renderPanel();
    } catch (e) {
      toast(backendError(e));
    }
  };
  $("paused-resume").onclick = async () => {
    const paused = ui.paused;
    try {
      await api.invoke("resume_batch", { outDir: null });
      if (ui.paused === paused) ui.paused = null;
      renderPanel();
    } catch (e) {
      toast(backendError(e));
    }
  };

  // Settings dialog.
  $("open-settings").onclick = () => openSettings();
  $("settings-done").onclick = () => $<HTMLDialogElement>("settings-dlg").close();
  $("lang-seg").onclick = (e) => {
    const v = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-value]")?.dataset.value;
    if (v) updateSettings({ language: v as Language });
  };
  $("parallel-seg").onclick = (e) => {
    const v = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-value]")?.dataset.value;
    if (v) updateSettings({ parallel: Number(v) });
  };
  $<HTMLSelectElement>("cookies").onchange = (e) => {
    const v = (e.target as HTMLSelectElement).value;
    updateSettings({ cookies_from: v ? (v as Browser) : null });
  };
  $<HTMLInputElement>("number-with-title").onchange = (e) =>
    updateSettings({ number_with_title: (e.target as HTMLInputElement).checked });
  $<HTMLInputElement>("auto-update").onchange = (e) =>
    updateSettings({ auto_update_ytdlp: (e.target as HTMLInputElement).checked });
  $("update-tools").onclick = async () => {
    updatingTools = true;
    renderTools();
    try {
      onDepsStatus(await api.invoke<DepsStatus>("update_deps", { force: true }));
      toast(t("settings.updated"), "ok");
    } catch (e) {
      toast(backendError(e));
    } finally {
      updatingTools = false;
      renderTools();
    }
  };
  $("open-logs").onclick = () => api.invoke("open_log_folder").catch((e) => toast(backendError(e)));
  $("open-logs").hidden = !isTauri;

  // Row details dialog.
  const detail = $<HTMLDialogElement>("detail-dlg");
  detail.addEventListener("close", () => (detailNumber = null));
  $("detail-close").onclick = () => detail.close();
  $("detail-copy").onclick = async () => {
    try {
      await navigator.clipboard.writeText($("detail-url").textContent ?? "");
      $("detail-copy").textContent = t("row.copied");
    } catch {
      /* clipboard may be unavailable */
    }
  };
  $("detail-show").onclick = () => {
    const pos = detailNumber != null ? rowPos.get(detailNumber) : undefined;
    const file = pos != null ? rows[pos].file_path : null;
    if (file) void openPath(file);
  };

  // Close guard: Rust prevents the close while a batch runs and asks us.
  const closeDlg = $<HTMLDialogElement>("close-dlg");
  $("close-cancel").onclick = () => closeDlg.close();
  $("close-confirm").onclick = async () => {
    $<HTMLButtonElement>("close-confirm").disabled = true;
    try {
      await saveChain;
      await api.invoke("quit_app");
    } catch (e) {
      $("close-confirm").removeAttribute("disabled");
      closeDlg.close();
      toast(backendError(e));
    }
  };

  // Light-dismiss for dialogs: click on the backdrop closes them.
  for (const dlg of document.querySelectorAll<HTMLDialogElement>("dialog[data-dismiss]")) {
    dlg.addEventListener("click", (e) => {
      if (e.target === dlg) dlg.close();
    });
  }
}

function openSettings() {
  renderSettings();
  const dlg = $<HTMLDialogElement>("settings-dlg");
  if (!dlg.open) dlg.showModal();
}

async function init() {
  if (!isTauri) {
    $("desktop-notice").hidden = false;
    document.body.classList.add("ready");
    return;
  }
  $("desktop-notice").hidden = true;
  api = await createBridge();
  $("desktop-app").hidden = false;

  settings = await api.invoke<Settings>("get_settings");
  setLanguage(settings.language);

  list = new VirtualList<JobView>($("rows"), ROW_HEIGHT, renderRow);

  // Subscribe before reading state so no event between the two is lost.
  await Promise.all([
    api.listen("batch:started", onBatchStarted),
    api.listen("job:update", onJobUpdate),
    api.listen("log:line", onLogLine),
    api.listen("batch:finished", onBatchFinished),
    api.listen("batch:paused", onBatchPaused),
    api.listen("deps:progress", onDepsProgress),
    api.listen("deps:status", onDepsStatus),
    api.listen("app:close-requested", () => {
      const dlg = $<HTMLDialogElement>("close-dlg");
      $<HTMLButtonElement>("close-confirm").disabled = false;
      if (!dlg.open) dlg.showModal();
    }),
  ]);
  const [status, running] = await Promise.all([
    api.invoke<DepsStatus>("deps_status"),
    api.invoke<boolean>("is_running"),
  ]);
  onDepsStatus(status);
  ui.running = running;

  bindControls();
  renderAll();
  document.body.classList.add("ready");
  $("paste").focus();
  await api.invoke("startup_status", { ready: true });
}

init().catch((e) => {
  console.error(e);
  document.body.classList.add("ready");
  toast(backendError(e));
  if (isTauri && api) void api.invoke("startup_status", { ready: false }).catch(() => undefined);
});
