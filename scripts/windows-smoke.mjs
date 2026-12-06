import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const restart = process.argv.includes("--restart");
const cdpPort = 19552;

async function eventually(check, description, millis = 180_000) {
  const deadline = Date.now() + millis;
  let cause;
  while (Date.now() < deadline) {
    try {
      const result = await check();
      if (result) return result;
    } catch (error) {
      cause = error;
    }
    await sleep(150);
  }
  throw new Error(`Timed out: ${description}`, { cause });
}

const target = await eventually(async () => {
  const response = await fetch(`http://127.0.0.1:${cdpPort}/json/list`);
  return (await response.json()).find((page) => page.type === "page" && page.title === "UnkiMediaDownloader");
}, "WebView2 debugging target", 30_000);
const socket = new WebSocket(target.webSocketDebuggerUrl);
await once(socket, "open");
let next = 0;
const responses = new Map();
socket.addEventListener("message", ({ data }) => {
  const response = JSON.parse(data);
  const callback = responses.get(response.id);
  if (callback) callback(response);
});
socket.addEventListener("close", () => {
  for (const callback of responses.values()) callback({ error: { message: "Desktop webview closed" } });
});

function evaluate(expression) {
  return new Promise((resolve, reject) => {
    const id = ++next;
    const timeout = setTimeout(() => {
      responses.delete(id);
      reject(new Error("Timed out waiting for desktop IPC"));
    }, 30_000);
    responses.set(id, (message) => {
      clearTimeout(timeout);
      responses.delete(id);
      if (message.error || message.result?.exceptionDetails) {
        reject(new Error(message.error?.message ?? message.result.exceptionDetails.exception?.description ?? "Desktop expression failed"));
      } else {
        resolve(message.result?.result.value);
      }
    });
    socket.send(JSON.stringify({ id, method: "Runtime.evaluate", params: { expression, awaitPromise: true, returnByValue: true } }));
  });
}

const invoke = (command, args) => evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args ?? {})})`);

async function childOutput(command, args) {
  const process = spawn(command, args, { windowsHide: true, timeout: 60_000 });
  const buffers = { stdout: [], stderr: [] };
  for (const name of ["stdout", "stderr"]) process[name].on("data", (chunk) => buffers[name].push(chunk));
  const [code] = await once(process, "close");
  if (code !== 0) throw new Error(`Media command exited ${code}: ${Buffer.concat(buffers.stderr).toString()}`);
  return Buffer.concat(buffers.stdout).toString();
}

async function localFixture(tools, folder) {
  const source = join(folder, "fixture.webm");
  await childOutput(tools.ffmpeg.path, ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=red:s=128x96:r=10", "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=44100", "-t", "1", "-c:v", "libvpx-vp9", "-c:a", "libopus", source]);
  const payload = await readFile(source);
  const server = createServer((request, response) => {
    response.writeHead(200, { "content-type": "video/webm", "content-length": payload.length });
    response.end(request.method === "HEAD" ? undefined : payload);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  try {
    const address = `http://127.0.0.1:${server.address().port}/fixture.webm`;
    for (const [extension, flags] of [
      ["mp4", ["--merge-output-format", "mp4", "--remux-video", "mp4"]],
      ["mp3", ["-x", "--audio-format", "mp3"]],
    ]) {
      const report = await childOutput(tools.ytdlp.path, [
        "--ignore-config", "--no-plugin-dirs", "--no-remote-components", "--no-js-runtimes", "--no-simulate",
        "--ffmpeg-location", dirname(tools.ffmpeg.path), "--print", "after_move:UMDFILE|%(filepath)j",
        "-P", folder, "-o", "converted.%(ext)s", ...flags, "--", address,
      ]);
      const marker = report.split(/\r?\n/).find((line) => line.startsWith("UMDFILE|"));
      assert.ok(marker, "yt-dlp reports the completed file");
      const output = JSON.parse(marker.slice("UMDFILE|".length));
      const probe = await childOutput(join(dirname(tools.ffmpeg.path), "ffprobe.exe"), ["-v", "error", "-show_entries", "format=format_name", "-of", "default=nw=1:nk=1", output]);
      assert.ok(probe.trim().split(",").includes(extension), `ffprobe confirms a real ${extension} container`);
      assert.ok((await stat(output)).size > 0);
    }
  } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
}

async function waitForUI(predicate, description, millis) {
  return eventually(() => evaluate(predicate), description, millis);
}

const folder = await mkdtemp(join(tmpdir(), "Unki (Видео שלום) "));
let saved;
try {
  assert.equal(await evaluate(`document.body.classList.contains("ready") && !document.getElementById("desktop-app").hidden`), true);
  const current = await invoke("get_settings");
  if (restart) assert.equal(current.parallel, 5, "a saved setting is loaded on restart");
  if (!restart) saved = current;
  const status = await eventually(async () => {
    const status = await invoke("deps_status");
    return !status.busy && status;
  }, "Windows dependency installation or cached tool detection", 300_000);
  assert.equal(status.ready, true, status.error_detail ?? "All tools must be ready");
  const tools = Object.fromEntries(status.tools.map((tool) => [tool.tool, tool]));
  for (const name of ["ytdlp", "ffmpeg", "deno"]) {
    assert.equal(tools[name].source, "appdata");
    assert.ok(tools[name].version);
  }
  if (!restart) {
    const parsed = await invoke("parse_links", { text: "hello https://youtu.be/abcdefghijk?si=x and https://www.youtube.com/watch?v=abcdefghijk then https://www.tiktok.com/@fixture/photo/1234567890" });
    assert.equal(parsed.links.length, 2);
    assert.equal(parsed.duplicates, 1);
    assert.equal(parsed.links[0].url, "https://www.youtube.com/watch?v=abcdefghijk");
    const paste = (text) => evaluate(`(() => { const paste = document.getElementById("paste"); paste.value = ${JSON.stringify(text)}; paste.dispatchEvent(new Event("input")); return true; })()`);
    await invoke("save_settings", { settings: { ...current, parallel: 5, auto_update_ytdlp: false, out_dir: folder } });
    await paste("not a URL");
    assert.equal(await evaluate(`document.getElementById("go").disabled`), true);
    await paste("https://www.tiktok.com/@fixture/photo/1234567890");
    await waitForUI(`!document.getElementById("go").disabled`, "paste controls recognized photo URL");
    await evaluate(`document.getElementById("go").click()`);
    await waitForUI(`!document.getElementById("log-view").hidden && document.getElementById("summary").textContent.toLowerCase().includes("1 skipped")`, "real Rust queue emits the skipped result");
    await localFixture(tools, folder);
    const publicUrl = process.env.UNKI_PUBLIC_MEDIA_URL?.trim();
    if (publicUrl) {
      const parsed = await invoke("parse_links", { text: publicUrl });
      assert.equal(parsed.links.length, 1, "provide one supported public video URL");
      assert.notEqual(parsed.links[0].kind, "playlist");
      assert.notEqual(parsed.links[0].kind, "photo");
      await writeFile(join(folder, "001.mp4"), "keep");
      const run = async (format, quality) => {
        await invoke("start_batch", { links: parsed.links, opts: { format, quality, naming: "numbered", out_dir: folder, parallel: 1, cookies_from: null } });
        await waitForUI(`document.getElementById("summary").textContent.toLowerCase().includes("1 done")`, `public site real ${format} reaches the desktop job list`);
      };
      await run("mp4", "720");
      await run("mp3", "best");
      assert.equal(await readFile(join(folder, "001.mp4"), "utf8"), "keep");
      const outputs = await readdir(folder);
      assert.ok(outputs.includes("002.mp4") && outputs.includes("003.mp3"));
    }
    console.log("Desktop launch, IPC, tool setup, queue skip, and local MP4/MP3 fixture verified.");
  } else {
    console.log("Desktop restart, saved settings, and cached tools verified.");
  }
} finally {
  if (saved && socket.readyState === WebSocket.OPEN) {
    await invoke("save_settings", { settings: { ...saved, parallel: 5, auto_update_ytdlp: false } }).catch(() => {});
  }
  if (socket.readyState === WebSocket.OPEN) {
    const closed = once(socket, "close");
    await evaluate(`(() => { void window.__TAURI_INTERNALS__.invoke("quit_app").catch(() => {}); return true; })()`).catch(() => {});
    await Promise.race([closed, sleep(10_000)]);
  }
  socket.close();
  await rm(folder, { recursive: true, force: true });
}
