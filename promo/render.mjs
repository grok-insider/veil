// Deterministic frame-by-frame Three.js + HUD -> FFmpeg H.264 MP4 renderer for X.com.
// Usage:
//   node render.mjs                  -> Full 1920x1080 @ 60fps MP4 + audio + keyframe previews
//   node render.mjs --keyframes-only -> Fast ~2s render of 8 representative act keyframes

import http from "node:http";
import { readFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join, extname, dirname, resolve } from "node:path";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(__dirname, "..");
const FONTS_DIR = join(REPO_ROOT, "crates", "veil", "assets", "fonts");
const OUT_DIR = join(__dirname, "out");
const PREVIEW_DIR = join(OUT_DIR, "preview");
const AUDIO_WAV = join(OUT_DIR, "audio.wav");
const OUT_MP4 = join(OUT_DIR, "veil-demo-x.mp4");

const KEYFRAMES_ONLY = process.argv.includes("--keyframes-only");

// Representative timestamps across all 7 acts (in seconds)
const KEYFRAME_SECONDS = [
  { name: "01-hook", sec: 1.8 },
  { name: "02-snap-loupe", sec: 4.5 },
  { name: "03-drag-veil", sec: 7.2 },
  { name: "04-annotate-mid", sec: 12.85 },
  { name: "05-annotate-full", sec: 15.4 },
  { name: "06-clean-frame-toast", sec: 17.6 },
  { name: "07-floating-pins", sec: 21.8 },
  { name: "08-arch-bento", sec: 24.4 },
  { name: "09-outro-lockup", sec: 26.8 },
];

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".png": "image/png",
  ".ttf": "font/ttf",
  ".svg": "image/svg+xml",
  ".json": "application/json",
};

function startServer() {
  return new Promise((resolveServer) => {
    const server = http.createServer((req, res) => {
      const urlPath = decodeURIComponent((req.url || "/").split("?")[0]);
      let filePath;
      if (urlPath.startsWith("/fonts/")) {
        filePath = join(FONTS_DIR, urlPath.slice("/fonts/".length));
      } else if (urlPath === "/") {
        filePath = join(__dirname, "scene", "index.html");
      } else {
        filePath = join(__dirname, urlPath.replace(/^\/+/, ""));
      }

      if (!existsSync(filePath)) {
        res.writeHead(404);
        res.end("Not found: " + urlPath);
        return;
      }
      const ext = extname(filePath);
      res.writeHead(200, { "Content-Type": MIME[ext] || "application/octet-stream" });
      res.end(readFileSync(filePath));
    });
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      resolveServer({ server, port });
    });
  });
}

async function waitForChrome(debugPort) {
  for (let i = 0; i < 60; i++) {
    try {
      const res = await fetch(`http://127.0.0.1:${debugPort}/json`);
      const list = await res.json();
      const page = list.find((t) => t.type === "page");
      if (page?.webSocketDebuggerUrl) return page.webSocketDebuggerUrl;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 120));
  }
  throw new Error("Timed out waiting for Chrome CDP");
}

function createCdp(wsUrl) {
  return new Promise((resolveCdp, rejectCdp) => {
    const ws = new WebSocket(wsUrl);
    let nextId = 1;
    const pending = new Map();

    ws.addEventListener("open", () => {
      const send = (method, params = {}) =>
        new Promise((res, rej) => {
          const id = nextId++;
          pending.set(id, { res, rej });
          ws.send(JSON.stringify({ id, method, params }));
        });
      resolveCdp({ ws, send });
    });
    ws.addEventListener("error", rejectCdp);
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && pending.has(msg.id)) {
        const { res, rej } = pending.get(msg.id);
        pending.delete(msg.id);
        if (msg.error) rej(new Error(`${msg.error.message} (${msg.error.code})`));
        else res(msg.result);
      }
    });
  });
}

async function main() {
  mkdirSync(OUT_DIR, { recursive: true });
  mkdirSync(PREVIEW_DIR, { recursive: true });

  const { server, port } = await startServer();
  const debugPort = 9300 + Math.floor(Math.random() * 500);

  const chrome = spawn(
    "google-chrome",
    [
      "--headless=new",
      `--remote-debugging-port=${debugPort}`,
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--use-gl=angle",
      "--use-angle=gl-egl",
      "--ignore-gpu-blocklist",
      "--hide-scrollbars",
      "--window-size=1920,1080",
      "about:blank",
    ],
    { stdio: "pipe" }
  );

  let ffmpeg = null;
  try {
    const wsUrl = await waitForChrome(debugPort);
    const cdp = await createCdp(wsUrl);

    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1920,
      height: 1080,
      deviceScaleFactor: 1,
      mobile: false,
    });

    await cdp.send("Page.navigate", { url: `http://127.0.0.1:${port}/` });

    // Wait for window.__ready
    for (let i = 0; i < 120; i++) {
      const ev = await cdp.send("Runtime.evaluate", {
        expression: `JSON.stringify({ ready: !!window.__ready, err: window.__bootError || null, total: window.TOTAL_FRAMES || 0, fps: window.FPS || 60 })`,
        returnByValue: true,
      });
      const info = JSON.parse(ev.result.value);
      if (info.err) throw new Error("Scene boot error: " + info.err);
      if (info.ready) {
        console.log(`Scene ready: ${info.total} frames @ ${info.fps} fps`);
        break;
      }
      await new Promise((r) => setTimeout(r, 100));
    }

    const totalEv = await cdp.send("Runtime.evaluate", {
      expression: "window.TOTAL_FRAMES",
      returnByValue: true,
    });
    const totalFrames = Number(totalEv.result.value);

    // Map keyframe indices for preview saving
    const keyframeMap = new Map();
    for (const kf of KEYFRAME_SECONDS) {
      keyframeMap.set(Math.round(kf.sec * 60), kf.name);
    }

    if (KEYFRAMES_ONLY) {
      const t0 = Date.now();
      for (const [frameIdx, name] of keyframeMap.entries()) {
        await cdp.send("Runtime.evaluate", {
          expression: `new Promise(r => { window.renderFrame(${frameIdx}); requestAnimationFrame(() => r(true)); })`,
          awaitPromise: true,
          returnByValue: true,
        });
        const shot = await cdp.send("Page.captureScreenshot", {
          format: "png",
          fromSurface: true,
        });
        const pngBuf = Buffer.from(shot.data, "base64");
        const outPath = join(PREVIEW_DIR, `${name}.png`);
        writeFileSync(outPath, pngBuf);
        console.log(`Saved keyframe ${name}.png (frame ${frameIdx})`);
      }
      console.log(`Keyframes done in ${((Date.now() - t0) / 1000).toFixed(2)}s`);
      cdp.ws.close();
      return;
    }

    // Full MP4 render piping lossless PNGs into FFmpeg + muxing procedural audio!
    const ffArgs = [
      "-y",
      "-f",
      "image2pipe",
      "-vcodec",
      "png",
      "-framerate",
      "60",
      "-i",
      "-",
    ];
    if (existsSync(AUDIO_WAV)) {
      ffArgs.push("-i", AUDIO_WAV);
    }
    ffArgs.push(
      "-c:v",
      "libx264",
      "-profile:v",
      "high",
      "-level:v",
      "4.2",
      "-pix_fmt",
      "yuv420p",
      "-crf",
      "15",
      "-preset",
      "medium",
      "-movflags",
      "+faststart"
    );
    if (existsSync(AUDIO_WAV)) {
      ffArgs.push("-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-shortest");
    }
    ffArgs.push(OUT_MP4);

    ffmpeg = spawn("ffmpeg", ffArgs, { stdio: ["pipe", "pipe", "pipe"] });
    let ffErr = "";
    ffmpeg.stderr.on("data", (d) => {
      ffErr += d.toString();
    });

    const tStart = Date.now();
    for (let f = 0; f < totalFrames; f++) {
      await cdp.send("Runtime.evaluate", {
        expression: `new Promise(r => { window.renderFrame(${f}); requestAnimationFrame(() => r(true)); })`,
        awaitPromise: true,
        returnByValue: true,
      });
      const shot = await cdp.send("Page.captureScreenshot", {
        format: "png",
        fromSurface: true,
      });
      const pngBuf = Buffer.from(shot.data, "base64");

      if (keyframeMap.has(f)) {
        writeFileSync(join(PREVIEW_DIR, `${keyframeMap.get(f)}.png`), pngBuf);
      }

      if (!ffmpeg.stdin.write(pngBuf)) {
        await new Promise((r) => ffmpeg.stdin.once("drain", r));
      }

      if ((f + 1) % 180 === 0 || f === totalFrames - 1) {
        const elapsed = (Date.now() - tStart) / 1000;
        const fps = ((f + 1) / elapsed).toFixed(1);
        console.log(`Rendered ${f + 1}/${totalFrames} frames (${fps} fps, ${elapsed.toFixed(1)}s elapsed)`);
      }
    }

    ffmpeg.stdin.end();
    const exitCode = await new Promise((resolveCode) => ffmpeg.on("close", resolveCode));
    if (exitCode !== 0) {
      throw new Error(`ffmpeg failed (code ${exitCode}):\n${ffErr.slice(-1500)}`);
    }

    console.log(`\nDONE! Final X.com video: ${OUT_MP4}`);
    cdp.ws.close();
  } finally {
    chrome.kill("SIGKILL");
    server.close();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
