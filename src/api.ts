// The only place that talks to Tauri.

import type { EventMap } from "./types";

export interface Bridge {
  /** Argument keys are camelCase (Tauri v2 default); struct fields inside stay snake_case. */
  invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  listen<K extends keyof EventMap>(event: K, cb: (payload: EventMap[K]) => void): Promise<() => void>;
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
}

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export async function createBridge(): Promise<Bridge> {
  const [{ invoke }, { listen }, { getCurrentWindow }] = await Promise.all([
    import("@tauri-apps/api/core"),
    import("@tauri-apps/api/event"),
    import("@tauri-apps/api/window"),
  ]);
  const win = getCurrentWindow();
  return {
    invoke: <T>(cmd: string, args?: Record<string, unknown>) => invoke<T>(cmd, args),
    listen: <K extends keyof EventMap>(event: K, cb: (payload: EventMap[K]) => void) =>
      listen<EventMap[K]>(event, (e) => cb(e.payload)),
    minimize: () => win.minimize(),
    toggleMaximize: () => win.toggleMaximize(),
    // Goes through CloseRequested, so Rust can ask "Stop and quit?" while downloads run.
    close: () => win.close(),
  };
}
