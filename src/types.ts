// Mirrors of the Rust types sent over IPC (serde names, snake_case fields).

export type Platform = "youtube" | "instagram" | "tiktok";
export type LinkKind = "video" | "playlist" | "photo" | "short";

export interface ParsedLink {
  index: number;
  platform: Platform;
  kind: LinkKind;
  url: string;
  key: string;
}

export interface ParseResult {
  links: ParsedLink[];
  counts: Partial<Record<Platform, number>>;
  ignored: number;
  duplicates: number;
}

export type Quality = "best" | "2160" | "1440" | "1080" | "720" | "480" | "360";
export type Format = "mp4" | "mp3";
export type Naming = "original" | "numbered" | "numbered_title";
export type Browser = "firefox" | "edge" | "chrome" | "brave";
export type Language = "en" | "ru";

export interface DownloadOptions {
  quality: Quality;
  format: Format;
  naming: Naming;
  out_dir: string;
  parallel: number;
  cookies_from: Browser | null;
}

export interface Settings {
  quality: Quality;
  format: Format;
  naming: Naming;
  number_with_title: boolean;
  out_dir: string;
  parallel: number;
  cookies_from: Browser | null;
  auto_update_ytdlp: boolean;
  language: Language;
}

export type JobState =
  | "queued"
  | "fetching"
  | "downloading"
  | "merging"
  | "converting"
  | "done"
  | "failed"
  | "cancelled"
  | "skipped";

export const FINAL_STATES: ReadonlySet<JobState> = new Set(["done", "failed", "cancelled", "skipped"]);

export interface JobView {
  index: number;
  number: number;
  platform: Platform;
  kind: LinkKind;
  url: string;
  state: JobState;
  title: string | null;
  percent: number | null;
  speed: string | null;
  eta: string | null;
  file_path: string | null;
  error: string | null;
  error_key: string | null;
}

export interface BatchStarted {
  batch_id: number;
  pad: number;
  out_dir: string;
  jobs: JobView[];
}

export interface BatchFinished {
  batch_id: number;
  done: number;
  failed: number;
  skipped: number;
  cancelled: number;
  out_dir: string;
}

export interface LogLine {
  index: number;
  stream: "stdout" | "stderr";
  text: string;
}

export interface BatchPaused {
  batch_id: number;
  error: string;
  error_key: string;
}

export type Tool = "ytdlp" | "ffmpeg" | "deno";

export interface ToolInfo {
  tool: Tool;
  name: string;
  version: string | null;
  source: "appdata" | "path" | "missing";
  path: string | null;
}

export interface DepsStatus {
  ready: boolean;
  busy: boolean;
  error: string | null;
  error_detail: string | null;
  tools: ToolInfo[];
}

export interface DepsProgress {
  tool: Tool;
  name: string;
  percent: number | null;
  state: "checking" | "downloading" | "verifying" | "extracting" | "ready" | "updating" | "error";
}

/** Event name → payload. */
export interface EventMap {
  "batch:started": BatchStarted;
  "job:update": JobView;
  "log:line": LogLine;
  "batch:finished": BatchFinished;
  "batch:paused": BatchPaused;
  "deps:progress": DepsProgress;
  "deps:status": DepsStatus;
  "app:close-requested": null;
}
