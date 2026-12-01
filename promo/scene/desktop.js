// High-DPI (2560x1440 = 2x logical 1280x720) Linux/Hyprland desktop +
// pixel-faithful Veil overlay renderer for Three.js CanvasTexture.

export const LOGICAL_W = 1280;
export const LOGICAL_H = 720;
export const DPR = 2;

export const PALETTE = {
  bg: "#0b0d12",
  surface: "#12151c",
  raised: "#181c26",
  well: "#0d0f14",
  border: "rgba(255, 255, 255, 0.11)",
  borderStrong: "rgba(255, 255, 255, 0.18)",
  ink: "#f2f4f8",
  inkMuted: "#8b93a5",
  stormlight: "#9cc4ff",
  onStormlight: "#0b0d12",
  garnet: "#e5484d",
  amber: "#f5a623",
  yellow: "#f7d154",
  verdigris: "#3dbc80",
  white: "#f2f2f2",
};

export const PALETTE_6 = [
  PALETTE.garnet,
  PALETTE.amber,
  PALETTE.yellow,
  PALETTE.verdigris,
  PALETTE.stormlight,
  PALETTE.white,
];

// Easing helpers
export function clamp01(x) {
  return x < 0 ? 0 : x > 1 ? 1 : x;
}
export function smoothstep(a, b, x) {
  const t = clamp01((x - a) / (b - a));
  return t * t * (3 - 2 * t);
}
export function easeOutCubic(x) {
  const t = clamp01(x);
  return 1 - (1 - t) ** 3;
}
export function easeOutQuint(x) {
  const t = clamp01(x);
  return 1 - (1 - t) ** 5;
}
export function easeInOutCubic(x) {
  const t = clamp01(x);
  return t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2;
}
export function easeOutBack(x) {
  const t = clamp01(x);
  const c1 = 1.70158;
  const c3 = c1 + 1;
  return 1 + c3 * (t - 1) ** 3 + c1 * (t - 1) ** 2;
}
export function lerp(a, b, t) {
  return a + (b - a) * t;
}

export function roundRectPath(ctx, x, y, w, h, r) {
  const rr = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.arcTo(x + w, y, x + w, y + h, rr);
  ctx.arcTo(x + w, y + h, x, y + h, rr);
  ctx.arcTo(x, y + h, x, y, rr);
  ctx.arcTo(x, y, x + w, y, rr);
  ctx.closePath();
}

// Crop rectangle used for Acts 2-4
export const CROP_FINAL = { x: 204, y: 108, w: 936, h: 484 };
export const ZED_WINDOW = { x: 46, y: 52, w: 668, h: 616 };
export const GHOSTTY_WINDOW = { x: 734, y: 52, w: 500, h: 356 };
export const METRICS_WINDOW = { x: 734, y: 428, w: 500, h: 240 };

// Build the crisp static developer desktop (cached once into an offscreen 2560x1440 canvas)
export function createBaseDesktopCanvas() {
  const canvas = document.createElement("canvas");
  canvas.width = LOGICAL_W * DPR;
  canvas.height = LOGICAL_H * DPR;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  ctx.scale(DPR, DPR);

  // Subtle architectural obsidian wallpaper with soft radial Stormlight ambiance
  const bgGrad = ctx.createLinearGradient(0, 0, LOGICAL_W, LOGICAL_H);
  bgGrad.addColorStop(0, "#0b0e14");
  bgGrad.addColorStop(0.5, "#0e131d");
  bgGrad.addColorStop(1, "#090b10");
  ctx.fillStyle = bgGrad;
  ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);

  // Diagonal architectural light bands
  const glow1 = ctx.createRadialGradient(280, 180, 10, 280, 180, 520);
  glow1.addColorStop(0, "rgba(156, 196, 255, 0.08)");
  glow1.addColorStop(1, "rgba(156, 196, 255, 0)");
  ctx.fillStyle = glow1;
  ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);

  const glow2 = ctx.createRadialGradient(1040, 540, 10, 1040, 540, 480);
  glow2.addColorStop(0, "rgba(61, 188, 128, 0.05)");
  glow2.addColorStop(1, "rgba(61, 188, 128, 0)");
  ctx.fillStyle = glow2;
  ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);

  // Subtle dot grid on wallpaper
  ctx.fillStyle = "rgba(156, 196, 255, 0.06)";
  for (let gx = 24; gx < LOGICAL_W; gx += 32) {
    for (let gy = 48; gy < LOGICAL_H; gy += 32) {
      ctx.fillRect(gx, gy, 1, 1);
    }
  }

  // ---- Waybar top bar (32px) ----
  ctx.fillStyle = "#0a0c10";
  ctx.fillRect(0, 0, LOGICAL_W, 32);
  ctx.fillStyle = "rgba(255,255,255,0.07)";
  ctx.fillRect(0, 31.5, LOGICAL_W, 1);

  // Workspaces
  ctx.font = "500 11px 'IBM Plex Mono', monospace";
  ctx.textBaseline = "middle";
  const ws = ["1", "2", "3", "4"];
  ws.forEach((label, idx) => {
    const wx = 18 + idx * 28;
    if (idx === 0) {
      roundRectPath(ctx, wx - 7, 6, 20, 20, 4);
      ctx.fillStyle = "rgba(156, 196, 255, 0.16)";
      ctx.fill();
      ctx.fillStyle = PALETTE.stormlight;
    } else {
      ctx.fillStyle = "#5c6475";
    }
    ctx.fillText(label, wx, 16);
  });

  // Center active window indicator
  ctx.fillStyle = "#9aa3b5";
  ctx.textAlign = "center";
  ctx.fillText("veil  ·  crates/veil/src/overlay.rs", LOGICAL_W / 2, 16);

  // Right Waybar tray (including Veil tray icon!)
  ctx.textAlign = "right";
  ctx.fillStyle = "#7a8396";
  ctx.fillText("DP-1  2560×1440  144Hz   ·   VRAM 0.0 MB   ·   22:20", LOGICAL_W - 18, 16);
  ctx.textAlign = "left";

  // Small Veil tray viewfinder icon next to status
  drawVeilMark(ctx, LOGICAL_W - 356, 9, 14);

  // ---- Window 1: Zed Code Editor ----
  drawWindowShell(ctx, ZED_WINDOW, "zed", "veil / crates / veil / src / overlay.rs");
  drawZedContent(ctx, ZED_WINDOW);

  // ---- Window 2: Ghostty Terminal ----
  drawWindowShell(ctx, GHOSTTY_WINDOW, "ghostty", "cargo test --workspace");
  drawGhosttyContent(ctx, GHOSTTY_WINDOW);

  // ---- Window 3: Rune GPU Monitor ----
  drawWindowShell(ctx, METRICS_WINDOW, "veil-daemon", "rune::gpu · resident slot telemetry");
  drawMetricsContent(ctx, METRICS_WINDOW);

  return canvas;
}

export function drawVeilMark(ctx, x, y, size) {
  const s = size;
  const b = Math.max(2, s * 0.28);
  const t = Math.max(1.5, s * 0.11);
  ctx.save();
  ctx.strokeStyle = "#f0f2f5";
  ctx.lineWidth = t;
  ctx.lineCap = "square";

  // 4 corner brackets
  ctx.beginPath();
  // TL
  ctx.moveTo(x, y + b);
  ctx.lineTo(x, y);
  ctx.lineTo(x + b, y);
  // TR
  ctx.moveTo(x + s - b, y);
  ctx.lineTo(x + s, y);
  ctx.lineTo(x + s, y + b);
  // BL
  ctx.moveTo(x, y + s - b);
  ctx.lineTo(x, y + s);
  ctx.lineTo(x + b, y + s);
  // BR
  ctx.moveTo(x + s - b, y + s);
  ctx.lineTo(x + s, y + s);
  ctx.lineTo(x + s, y + s - b);
  ctx.stroke();

  // Center Stormlight reticle
  const dot = Math.max(2.5, s * 0.22);
  ctx.fillStyle = PALETTE.stormlight;
  ctx.fillRect(x + (s - dot) / 2, y + (s - dot) / 2, dot, dot);
  ctx.restore();
}

function drawWindowShell(ctx, r, app, title) {
  ctx.save();
  // Soft shadow
  ctx.shadowColor = "rgba(0, 0, 0, 0.52)";
  ctx.shadowBlur = 24;
  ctx.shadowOffsetY = 10;
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.fillStyle = "#101319";
  ctx.fill();
  ctx.restore();

  // Border
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.strokeStyle = "rgba(255, 255, 255, 0.09)";
  ctx.lineWidth = 1;
  ctx.stroke();

  // Title bar
  ctx.save();
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.clip();
  ctx.fillStyle = "#151922";
  ctx.fillRect(r.x, r.y, r.w, 32);
  ctx.fillStyle = "rgba(255, 255, 255, 0.06)";
  ctx.fillRect(r.x, r.y + 31.5, r.w, 1);

  // Subtle monochrome dots
  const dotColors = ["#3a4150", "#3a4150", "#3a4150"];
  dotColors.forEach((c, i) => {
    ctx.beginPath();
    ctx.arc(r.x + 16 + i * 14, r.y + 16, 4, 0, Math.PI * 2);
    ctx.fillStyle = c;
    ctx.fill();
  });

  // App badge + title
  ctx.font = "500 11px 'IBM Plex Mono', monospace";
  ctx.textBaseline = "middle";
  ctx.fillStyle = PALETTE.stormlight;
  ctx.fillText(app, r.x + 62, r.y + 16);
  ctx.fillStyle = "#6f7788";
  ctx.fillText("·  " + title, r.x + 62 + ctx.measureText(app).width + 8, r.y + 16);
  ctx.restore();
}

function drawZedContent(ctx, r) {
  ctx.save();
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.clip();

  // Sidebar
  const sideW = 148;
  ctx.fillStyle = "#0d1015";
  ctx.fillRect(r.x, r.y + 32, sideW, r.h - 32);
  ctx.fillStyle = "rgba(255,255,255,0.06)";
  ctx.fillRect(r.x + sideW, r.y + 32, 1, r.h - 32);

  const tree = [
    { txt: "crates/", indent: 0, dim: true },
    { txt: "veil-core/", indent: 1, dim: true },
    { txt: "document.rs", indent: 2, dim: false },
    { txt: "geometry.rs", indent: 2, dim: false },
    { txt: "session.rs", indent: 2, dim: false },
    { txt: "veil-export/", indent: 1, dim: true },
    { txt: "raster.rs", indent: 2, dim: false },
    { txt: "veil-platform/", indent: 1, dim: true },
    { txt: "wayland.rs", indent: 2, dim: false },
    { txt: "veil/src/", indent: 1, dim: true },
    { txt: "overlay.rs", indent: 2, active: true },
    { txt: "pin.rs", indent: 2, dim: false },
    { txt: "toast.rs", indent: 2, dim: false },
    { txt: "theme.rs", indent: 2, dim: false },
  ];

  ctx.font = "400 11px 'IBM Plex Mono', monospace";
  ctx.textBaseline = "middle";
  tree.forEach((item, idx) => {
    const ty = r.y + 52 + idx * 23;
    if (item.active) {
      ctx.fillStyle = "rgba(156, 196, 255, 0.13)";
      ctx.fillRect(r.x + 6, ty - 10, sideW - 12, 20);
      ctx.fillStyle = PALETTE.stormlight;
      ctx.fillRect(r.x + 6, ty - 10, 2, 20);
      ctx.fillStyle = "#eef2f9";
    } else {
      ctx.fillStyle = item.dim ? "#5c6475" : "#8b93a6";
    }
    ctx.fillText(item.txt, r.x + 14 + item.indent * 12, ty);
  });

  // Editor code lines
  const codeX = r.x + sideW + 18;
  const codeLines = [
    [
      ["// Freeze-first Wayland capture & in-place annotation", "#5c667a"],
    ],
    [
      ["use ", "#9cc4ff"],
      ["veil_core", "#e4e8f0"],
      ["::{", "#7d879b"],
      ["CaptureFrame", "#f5a623"],
      [", ", "#7d879b"],
      ["PALETTE_6", "#f5a623"],
      [", ", "#7d879b"],
      ["RectF", "#f5a623"],
      ["};", "#7d879b"],
    ],
    [
      ["use ", "#9cc4ff"],
      ["rune", "#e4e8f0"],
      ["::{", "#7d879b"],
      ["OverlayPlacement", "#f5a623"],
      [", ", "#7d879b"],
      ["Pixels", "#f5a623"],
      [", ", "#7d879b"],
      ["Shape", "#f5a623"],
      ["};", "#7d879b"],
    ],
    [],
    [
      ["/// 4-quad veil; crop pixels stay ", "#5c667a"],
      ["100% untouched", "#3dbc80"],
      [".", "#5c667a"],
    ],
    [
      ["pub fn ", "#9cc4ff"],
      ["compute_veil_quads", "#f2f4f8"],
      ["(screen: ", "#8e98ad"],
      ["RectF", "#f5a623"],
      [", crop: ", "#8e98ad"],
      ["RectF", "#f5a623"],
      [") -> [", "#8e98ad"],
      ["RectF", "#f5a623"],
      ["; ", "#8e98ad"],
      ["4", "#e5484d"],
      ["] {", "#8e98ad"],
    ],
    [
      ["    [", "#8e98ad"],
    ],
    [
      ["        RectF::new(", "#d5dbe6"],
      ["0.0", "#e5484d"],
      [", ", "#8e98ad"],
      ["0.0", "#e5484d"],
      [", screen.w, crop.y),", "#d5dbe6"],
    ],
    [
      ["        RectF::new(", "#d5dbe6"],
      ["0.0", "#e5484d"],
      [", crop.bottom(), screen.w, screen.h - crop.y),", "#d5dbe6"],
    ],
    [
      ["        RectF::new(", "#d5dbe6"],
      ["0.0", "#e5484d"],
      [", crop.y, crop.x, crop.h),", "#d5dbe6"],
    ],
    [
      ["        RectF::new(crop.right(), crop.y, w_rem, crop.h),", "#d5dbe6"],
    ],
    [
      ["    ]", "#8e98ad"],
    ],
    [
      ["}", "#8e98ad"],
    ],
    [],
    [
      ["impl ", "#9cc4ff"],
      ["VeilDaemon", "#f5a623"],
      [" {", "#8e98ad"],
    ],
    [
      ["    pub fn ", "#9cc4ff"],
      ["configure_overlay_slot", "#f2f4f8"],
      ["(slot: &mut ", "#8e98ad"],
      ["LayerSlot", "#f5a623"],
      [") {", "#8e98ad"],
    ],
    [
      ["        slot.", "#d5dbe6"],
      ["namespace", "#9cc4ff"],
      ["(", "#8e98ad"],
      ['"veil-overlay"', "#3dbc80"],
      [")", "#8e98ad"],
    ],
    [
      ["            .", "#d5dbe6"],
      ["placement", "#9cc4ff"],
      ["(OverlayPlacement::", "#8e98ad"],
      ["FullScreen", "#f5a623"],
      [")", "#8e98ad"],
    ],
    [
      ["            .", "#d5dbe6"],
      ["release_gpu_when_hidden", "#e5484d"],
      ["();  ", "#8e98ad"],
      ["// 0 MB idle VRAM", "#5c667a"],
    ],
    [
      ["    }", "#8e98ad"],
    ],
    [],
    [
      ["    pub fn ", "#9cc4ff"],
      ["apply_redact_1to1", "#f2f4f8"],
      ["(frame: &mut ", "#8e98ad"],
      ["CaptureFrame", "#f5a623"],
      [", rect: ", "#8e98ad"],
      ["RectF", "#f5a623"],
      [") {", "#8e98ad"],
    ],
    [
      ["        veil_export::", "#d5dbe6"],
      ["apply_redact", "#9cc4ff"],
      ["(frame, rect, RedactKind::", "#d5dbe6"],
      ["Pixelate", "#f5a623"],
      [" { block_px: ", "#d5dbe6"],
      ["10", "#e5484d"],
      [" });", "#d5dbe6"],
    ],
    [
      ["    }", "#8e98ad"],
    ],
    [
      ["}", "#8e98ad"],
    ],
  ];

  // Subtle active line highlight on line 19 (release_gpu_when_hidden)
  const lineH = 22.5;
  const startY = r.y + 52;
  ctx.fillStyle = "rgba(156, 196, 255, 0.055)";
  ctx.fillRect(r.x + sideW + 1, startY + 18 * lineH - 11, r.w - sideW - 1, lineH);

  ctx.font = "400 11.5px 'IBM Plex Mono', monospace";
  codeLines.forEach((tokens, idx) => {
    const ly = startY + idx * lineH;
    // Line number
    ctx.fillStyle = idx === 18 ? PALETTE.stormlight : "#444c5e";
    ctx.textAlign = "right";
    ctx.fillText(String(idx + 1), codeX + 18, ly);
    ctx.textAlign = "left";

    let cx = codeX + 32;
    for (const [text, color] of tokens) {
      ctx.fillStyle = color;
      ctx.fillText(text, cx, ly);
      cx += ctx.measureText(text).width;
    }
  });

  ctx.restore();
}

function drawGhosttyContent(ctx, r) {
  ctx.save();
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.clip();

  const x0 = r.x + 18;
  const y0 = r.y + 54;
  const lh = 22;

  const lines = [
    [["❯ ", "#3dbc80"], ["cargo test --workspace", "#f2f4f8"]],
    [["   Compiling ", "#6f7788"], ["veil-core, veil-export, veil", "#9aa3b5"]],
    [["     Running ", "#6f7788"], ["unittests crates/veil-core (94)", "#8b93a5"]],
    [["     Running ", "#6f7788"], ["unittests crates/veil-export (48)", "#8b93a5"]],
    [
      ["test result: ", "#d5dbe6"],
      ["ok.", "#3dbc80"],
      [" 142 passed; 0 failed; ", "#f2f4f8"],
      ["0.18s", "#9cc4ff"],
    ],
    [],
    [["❯ ", "#3dbc80"], ["env | grep VEIL_API", "#f2f4f8"]],
    [
      ["VEIL_API_KEY=", "#9aa3b5"],
      ["sk-live-9f82a4c7e1b08d42", "#e5484d"],
    ],
    [],
    [["❯ ", "#3dbc80"], ["veil status", "#f2f4f8"]],
    [
      ["daemon: ", "#7d879b"],
      ["active", "#3dbc80"],
      [" · socket ", "#7d879b"],
      ["$XDG_RUNTIME_DIR/veil/ipc.sock", "#9cc4ff"],
    ],
    [
      ["gpu: ", "#7d879b"],
      ["0.0 MB idle VRAM", "#f2f4f8"],
      [" · capture ", "#7d879b"],
      ["ext-image-copy-capture-v1", "#f5a623"],
    ],
    [["❯ ", "#3dbc80"], ["▌", "#9cc4ff"]],
  ];

  ctx.font = "400 11.5px 'IBM Plex Mono', monospace";
  ctx.textBaseline = "middle";
  lines.forEach((tokens, idx) => {
    const ly = y0 + idx * lh;
    let cx = x0;
    for (const [text, color] of tokens) {
      ctx.fillStyle = color;
      ctx.fillText(text, cx, ly);
      cx += ctx.measureText(text).width;
    }
  });

  ctx.restore();
}

function drawMetricsContent(ctx, r) {
  ctx.save();
  roundRectPath(ctx, r.x, r.y, r.w, r.h, 8);
  ctx.clip();

  const cards = [
    { label: "IDLE GPU VRAM", value: "0.0 MB", sub: "release_gpu_when_hidden", accent: PALETTE.stormlight },
    { label: "FREEZE LATENCY", value: "3.8 ms", sub: "parallel Wayland SHM", accent: PALETTE.verdigris },
    { label: "BINARY FOOTPRINT", value: "Rust + Rune", sub: "zero Electron · native", accent: PALETTE.amber },
  ];

  const pad = 16;
  const gap = 10;
  const cw = (r.w - pad * 2 - gap * 2) / 3;
  cards.forEach((card, i) => {
    const cx = r.x + pad + i * (cw + gap);
    const cy = r.y + 48;
    roundRectPath(ctx, cx, cy, cw, 78, 6);
    ctx.fillStyle = "#141821";
    ctx.fill();
    ctx.strokeStyle = "rgba(255,255,255,0.07)";
    ctx.lineWidth = 1;
    ctx.stroke();

    ctx.font = "500 9.5px 'IBM Plex Mono', monospace";
    ctx.fillStyle = "#6f7788";
    ctx.fillText(card.label, cx + 11, cy + 20);

    ctx.font = "600 16px 'IBM Plex Sans', sans-serif";
    ctx.fillStyle = card.accent;
    ctx.fillText(card.value, cx + 11, cy + 44);

    ctx.font = "400 9.5px 'IBM Plex Mono', monospace";
    ctx.fillStyle = "#788196";
    ctx.fillText(card.sub, cx + 11, cy + 64);
  });

  // Minimal waveform / frame-time sparkline
  const gx = r.x + pad;
  const gy = r.y + 142;
  const gw = r.w - pad * 2;
  const gh = 78;
  roundRectPath(ctx, gx, gy, gw, gh, 6);
  ctx.fillStyle = "#0d1016";
  ctx.fill();
  ctx.strokeStyle = "rgba(255,255,255,0.06)";
  ctx.stroke();

  ctx.font = "500 9.5px 'IBM Plex Mono', monospace";
  ctx.fillStyle = "#6f7788";
  ctx.fillText("FRAME BUDGET  ·  60 FPS (16.67 ms)", gx + 12, gy + 16);
  ctx.fillStyle = PALETTE.verdigris;
  ctx.textAlign = "right";
  ctx.fillText("p95 2.4 ms · 0 dropped", gx + gw - 12, gy + 16);
  ctx.textAlign = "left";

  // Sparkline bars
  const bars = 46;
  const bw = (gw - 24) / bars;
  for (let i = 0; i < bars; i++) {
    const v = 0.22 + 0.18 * Math.sin(i * 0.45) + 0.1 * Math.cos(i * 1.15);
    const bh = v * 38;
    ctx.fillStyle = i > 38 ? PALETTE.stormlight : "rgba(156, 196, 255, 0.34)";
    ctx.fillRect(gx + 12 + i * bw, gy + gh - 12 - bh, Math.max(2, bw - 3), bh);
  }

  ctx.restore();
}

// Apply real block pixelation from baseCanvas into target ctx inside rect (logical coords)
function drawRealPixelate(ctx, baseCanvas, rx, ry, rw, rh, blockPx = 8) {
  if (rw < 2 || rh < 2) return;
  const sx = Math.max(0, Math.round(rx * DPR));
  const sy = Math.max(0, Math.round(ry * DPR));
  const sw = Math.min(baseCanvas.width - sx, Math.round(rw * DPR));
  const sh = Math.min(baseCanvas.height - sy, Math.round(rh * DPR));
  if (sw <= 0 || sh <= 0) return;

  const bctx = baseCanvas.getContext("2d");
  const img = bctx.getImageData(sx, sy, sw, sh);
  const data = img.data;
  const step = blockPx * DPR;

  ctx.save();
  for (let by = 0; by < sh; by += step) {
    for (let bx = 0; bx < sw; bx += step) {
      let r = 0, g = 0, b = 0, count = 0;
      const yEnd = Math.min(sh, by + step);
      const xEnd = Math.min(sw, bx + step);
      for (let py = by; py < yEnd; py += 2) {
        for (let px = bx; px < xEnd; px += 2) {
          const idx = (py * sw + px) * 4;
          r += data[idx];
          g += data[idx + 1];
          b += data[idx + 2];
          count++;
        }
      }
      if (count > 0) {
        ctx.fillStyle = `rgb(${Math.round(r / count)},${Math.round(g / count)},${Math.round(b / count)})`;
        ctx.fillRect(
          rx + bx / DPR,
          ry + by / DPR,
          (xEnd - bx) / DPR + 0.3,
          (yEnd - by) / DPR + 0.3
        );
      }
    }
  }
  ctx.restore();
}

// Draw live 11x11 magnifying loupe reading real pixels from baseCanvas
function drawLoupe(ctx, baseCanvas, cursorX, cursorY, alpha) {
  if (alpha <= 0.01) return;
  const imgSize = 132;
  const pad = 6;
  const w = imgSize + pad * 2;
  const h = imgSize + pad * 2 + 44;

  // Smart placement (offset down-right of cursor, clamped inside screen)
  let lx = cursorX + 24;
  let ly = cursorY + 24;
  if (lx + w > LOGICAL_W - 14) lx = cursorX - w - 24;
  if (ly + h > LOGICAL_H - 14) ly = cursorY - h - 24;

  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.shadowColor = "rgba(0, 0, 0, 0.58)";
  ctx.shadowBlur = 22;
  ctx.shadowOffsetY = 8;
  roundRectPath(ctx, lx, ly, w, h, 6);
  ctx.fillStyle = PALETTE.surface;
  ctx.fill();
  ctx.restore();

  ctx.save();
  ctx.globalAlpha = alpha;
  roundRectPath(ctx, lx, ly, w, h, 6);
  ctx.strokeStyle = PALETTE.borderStrong;
  ctx.lineWidth = 1;
  ctx.stroke();

  // Sample 11x11 pixel grid around cursor (at logical 1x pixel steps from baseCanvas)
  const bctx = baseCanvas.getContext("2d");
  const cxPx = Math.round(cursorX * DPR);
  const cyPx = Math.round(cursorY * DPR);
  const sampleW = 11 * DPR;
  const sx = Math.max(0, Math.min(baseCanvas.width - sampleW, cxPx - 5 * DPR));
  const sy = Math.max(0, Math.min(baseCanvas.height - sampleW, cyPx - 5 * DPR));
  const imgData = bctx.getImageData(sx, sy, sampleW, sampleW).data;

  const cell = imgSize / 11;
  const gx = lx + pad;
  const gy = ly + pad;

  ctx.save();
  roundRectPath(ctx, gx, gy, imgSize, imgSize, 4);
  ctx.clip();

  let centerHex = "#9CC4FF";
  for (let row = 0; row < 11; row++) {
    for (let col = 0; col < 11; col++) {
      const px = col * DPR;
      const py = row * DPR;
      const i = (py * sampleW + px) * 4;
      const r = imgData[i];
      const g = imgData[i + 1];
      const b = imgData[i + 2];
      ctx.fillStyle = `rgb(${r},${g},${b})`;
      ctx.fillRect(gx + col * cell, gy + row * cell, cell + 0.4, cell + 0.4);
      if (row === 5 && col === 5) {
        centerHex =
          "#" +
          [r, g, b]
            .map((v) => v.toString(16).padStart(2, "0"))
            .join("")
            .toUpperCase();
      }
    }
  }

  // Subtle pixel grid
  ctx.strokeStyle = "rgba(255,255,255,0.06)";
  ctx.lineWidth = 0.5;
  for (let k = 1; k < 11; k++) {
    ctx.beginPath();
    ctx.moveTo(gx + k * cell, gy);
    ctx.lineTo(gx + k * cell, gy + imgSize);
    ctx.moveTo(gx, gy + k * cell);
    ctx.lineTo(gx + imgSize, gy + k * cell);
    ctx.stroke();
  }

  // Center Stormlight pixel reticle
  ctx.strokeStyle = PALETTE.stormlight;
  ctx.lineWidth = 1.5;
  ctx.strokeRect(gx + 5 * cell + 0.5, gy + 5 * cell + 0.5, cell - 1, cell - 1);
  ctx.restore();

  // Footer: swatch + hex + [C] + X:Y
  const fy = gy + imgSize + 15;
  roundRectPath(ctx, gx + 1, fy - 5, 10, 10, 2);
  ctx.fillStyle = centerHex;
  ctx.fill();
  ctx.strokeStyle = "rgba(255,255,255,0.2)";
  ctx.lineWidth = 0.75;
  ctx.stroke();

  ctx.font = "500 10.5px 'IBM Plex Mono', monospace";
  ctx.textBaseline = "middle";
  ctx.fillStyle = PALETTE.ink;
  ctx.fillText(centerHex, gx + 16, fy);

  // [C] keycap
  roundRectPath(ctx, lx + w - pad - 18, fy - 8, 17, 16, 3);
  ctx.fillStyle = PALETTE.raised;
  ctx.fill();
  ctx.strokeStyle = PALETTE.border;
  ctx.stroke();
  ctx.fillStyle = PALETTE.inkMuted;
  ctx.textAlign = "center";
  ctx.font = "500 9.5px 'IBM Plex Mono', monospace";
  ctx.fillText("C", lx + w - pad - 9.5, fy);

  ctx.textAlign = "left";
  ctx.fillStyle = PALETTE.inkMuted;
  ctx.font = "400 10px 'IBM Plex Mono', monospace";
  ctx.fillText(`X:${Math.round(cursorX)}  Y:${Math.round(cursorY)}`, gx + 1, fy + 18);

  ctx.restore();
}

// Exact Veil SVG icons copied verbatim from crates/veil/src/theme.rs (24x24 viewBox)
const VEIL_ICON_PATHS = {
  select: ["M4 4l7.07 17 2.51-7.39L21 11.07z"],
  arrow: ["M5 19L19 5", "M9 5h10v10"],
  rect: ["M5 5h14a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"],
  pen: ["M12 20h9", "M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"],
  highlight: [
    "m9 11-6 6v3h9l3-3",
    "m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4",
  ],
  redact: [
    "M3 3h6v6H3z",
    "M15 3h6v6h-6z",
    "M9 9h6v6H9z",
    "M3 15h6v6H3z",
    "M15 15h6v6h-6z",
  ],
  text: ["M4 7V4h16v3", "M9 20h6", "M12 4v16"],
  step: ["M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18z", "M10.5 9.5L12 8v8", "M10 16h4"],
  spot: [
    "M12 7a5 5 0 1 0 0 10a5 5 0 1 0 0-10z",
    "M12 2v2",
    "M12 20v2",
    "M4.93 4.93l1.41 1.41",
    "M17.66 17.66l1.41 1.41",
    "M2 12h2",
    "M20 12h2",
  ],
  heal: [
    "M15 4V2",
    "M15 16v-2",
    "M8 9h2",
    "M20 9h2",
    "M17.8 11.8L19 13",
    "M15 9h.01",
    "M17.8 6.2L19 5",
    "m3 21 9-9",
    "M12.2 6.2L11 5",
  ],
  erase: [
    "m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21",
    "M22 21H7",
    "m5 11 9 9",
  ],
  multi: [
    "M4.5 3h8A1.5 1.5 0 0 1 14 4.5v8a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 3 12.5v-8A1.5 1.5 0 0 1 4.5 3z",
    "M10 14v5a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2v-7a2 2 0 0 0-2-2h-5",
  ],
  undo: ["M3 7v6h6", "M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"],
  redo: ["M21 7v6h-6", "M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3L21 13"],
  frame: [
    "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M8 7h8a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H8a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1z",
  ],
  scroll: ["M12 3v18", "m8 7 4-4 4 4", "m8 17 4 4 4-4"],
  video: [
    "M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z",
    "m16 10 6-3v10l-6-3",
  ],
  copy: [
    "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2z",
    "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
  ],
  save: [
    "M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7",
    "M7 3v4a1 1 0 0 0 1 1h7",
  ],
  pin: [
    "M12 17v5",
    "M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z",
  ],
  syl: ["M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8Z"],
  rotate: ["M21 12a9 9 0 1 1-3-6.7L21 8", "M21 3v5h-5"],
  ghost: [
    "M9 10h.01",
    "M15 10h.01",
    "M12 2a8 8 0 0 0-8 8v12l3-3 2.5 2.5L12 19l2.5 2.5L17 19l3 3V10a8 8 0 0 0-8-8z",
  ],
  close: ["M18 6L6 18", "m6 6 12 12"],
};

const COMPILED_ICONS = Object.fromEntries(
  Object.entries(VEIL_ICON_PATHS).map(([k, paths]) => [k, paths.map((d) => new Path2D(d))])
);

function drawVeilIcon(ctx, name, cx, cy, size, color) {
  const paths = COMPILED_ICONS[name];
  if (!paths) return;
  const scale = size / 24;
  ctx.save();
  ctx.translate(cx - size / 2, cy - size / 2);
  ctx.scale(scale, scale);
  ctx.strokeStyle = color;
  ctx.lineWidth = 2.0;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  for (const p of paths) {
    ctx.stroke(p);
  }
  ctx.restore();
}

// Draw Veil's exact two-row contextual floating toolbar (matching overlay.rs BAR_W=676, BAR_H=76)
function drawToolbar(ctx, cx, y, activeTool, activeColorIdx, cleanFrameOn, copyPulse, alpha) {
  if (alpha <= 0.01) return;
  const barW = 676;
  const barH = 76;
  const x = Math.round(cx - barW / 2);

  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.shadowColor = "rgba(0, 0, 0, 0.58)";
  ctx.shadowBlur = 24;
  ctx.shadowOffsetY = 8;
  roundRectPath(ctx, x, y, barW, barH, 6);
  ctx.fillStyle = PALETTE.surface;
  ctx.fill();
  ctx.restore();

  ctx.save();
  ctx.globalAlpha = alpha;
  roundRectPath(ctx, x, y, barW, barH, 6);
  ctx.strokeStyle = PALETTE.borderStrong;
  ctx.lineWidth = 1;
  ctx.stroke();

  // Horizontal subtle divider between row 1 and row 2
  ctx.fillStyle = "rgba(255,255,255,0.06)";
  ctx.fillRect(x + 8, y + 38, barW - 16, 1);

  // Row 1: Select + 10 draw tools | Multi, Undo, Redo, Clean Frame, Scroll, Video, GIF
  // Exact math: 8 + 11*(36+3) = 437 -> sep +10 = 447 -> 6*(28+3) = 633 -> GIF 34 = 667 -> 9px right margin inside 676px!
  const tools = [
    { id: "select", key: "V", glyph: "select" },
    { id: "arrow", key: "1", glyph: "arrow" },
    { id: "rect", key: "2", glyph: "rect" },
    { id: "pen", key: "3", glyph: "pen" },
    { id: "highlight", key: "4", glyph: "highlight" },
    { id: "redact", key: "5", glyph: "redact" },
    { id: "text", key: "6", glyph: "text" },
    { id: "step", key: "7", glyph: "step" },
    { id: "spot", key: "8", glyph: "spot" },
    { id: "heal", key: "9", glyph: "heal" },
    { id: "erase", key: "E", glyph: "erase" },
  ];

  let tx = x + 8;
  const r1y = y + 6;
  for (const tool of tools) {
    const isActive = tool.id === activeTool;
    const bw = 36;
    const bh = 26;
    if (isActive) {
      roundRectPath(ctx, tx, r1y, bw, bh, 4);
      ctx.fillStyle = "rgba(156, 196, 255, 0.16)";
      ctx.fill();
      ctx.strokeStyle = PALETTE.stormlight;
      ctx.lineWidth = 1;
      ctx.stroke();
    }
    drawVeilIcon(ctx, tool.glyph, tx + 12, r1y + 13, 13.5, isActive ? PALETTE.stormlight : "#e4e8f0");
    ctx.font = "500 9.5px 'IBM Plex Mono', monospace";
    ctx.textBaseline = "middle";
    ctx.fillStyle = isActive ? PALETTE.stormlight : "#7a8396";
    ctx.fillText(tool.key, tx + 24, r1y + 13.5);
    tx += bw + 3;
  }

  // Separator
  ctx.fillStyle = "rgba(255,255,255,0.12)";
  ctx.fillRect(tx + 3, r1y + 4, 1, 18);
  tx += 10;

  // Extra mode icons: Multi, Undo, Redo (dimmed when stack empty), Frame [K], Scroll, Video, GIF
  const extras = [
    { id: "multi", glyph: "multi", w: 28 },
    { id: "undo", glyph: "undo", w: 28 },
    { id: "redo", glyph: "redo", w: 28, disabled: true },
    { id: "frame", glyph: "frame", w: 28, active: cleanFrameOn },
    { id: "scroll", glyph: "scroll", w: 28 },
    { id: "video", glyph: "video", w: 28 },
    { id: "gif", label: "GIF", w: 34 },
  ];

  for (const ex of extras) {
    if (ex.active) {
      roundRectPath(ctx, tx, r1y, ex.w, 26, 4);
      ctx.fillStyle = "rgba(156, 196, 255, 0.2)";
      ctx.fill();
      ctx.strokeStyle = PALETTE.stormlight;
      ctx.lineWidth = 1;
      ctx.stroke();
    }
    if (ex.label) {
      roundRectPath(ctx, tx, r1y + 2, ex.w, 22, 4);
      ctx.fillStyle = PALETTE.well;
      ctx.fill();
      ctx.strokeStyle = PALETTE.borderStrong;
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.font = "500 10px 'IBM Plex Mono', monospace";
      ctx.textAlign = "center";
      ctx.fillStyle = "#e4e8f0";
      ctx.fillText(ex.label, tx + ex.w / 2, r1y + 13.5);
      ctx.textAlign = "left";
    } else {
      const iconCol = ex.disabled
        ? "rgba(255, 255, 255, 0.22)"
        : ex.active
          ? PALETTE.stormlight
          : "#dce1ec";
      drawVeilIcon(ctx, ex.glyph, tx + ex.w / 2, r1y + 13, 13.5, iconCol);
    }
    tx += ex.w + 3;
  }

  // Row 2: 6 color swatches | S/M/L | Copy [Enter] + Save [^S] + Pin [^P] + Syl [^I] + X
  const r2y = y + 44;
  let sx = x + 10;
  PALETTE_6.forEach((col, i) => {
    const sel = i === activeColorIdx;
    roundRectPath(ctx, sx, r2y + 5, 16, 16, 3);
    ctx.fillStyle = col;
    ctx.fill();
    ctx.strokeStyle = sel ? PALETTE.stormlight : "rgba(255,255,255,0.16)";
    ctx.lineWidth = sel ? 1.8 : 1;
    ctx.stroke();
    sx += 21;
  });

  // Separator
  ctx.fillStyle = "rgba(255,255,255,0.12)";
  ctx.fillRect(sx + 3, r2y + 5, 1, 16);
  sx += 11;

  // S / M / L stroke presets
  ["S", "M", "L"].forEach((sz, idx) => {
    const isM = idx === 1;
    roundRectPath(ctx, sx, r2y + 3, 20, 20, 4);
    ctx.fillStyle = isM ? "rgba(156, 196, 255, 0.16)" : PALETTE.well;
    ctx.fill();
    ctx.strokeStyle = isM ? PALETTE.stormlight : PALETTE.border;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.font = "500 10px 'IBM Plex Mono', monospace";
    ctx.textAlign = "center";
    ctx.fillStyle = isM ? PALETTE.stormlight : "#8a92a4";
    ctx.fillText(sz, sx + 10, r2y + 13.5);
    sx += 25;
  });
  ctx.textAlign = "left";

  // Action buttons right-aligned symmetrically inside barW = 676
  let ax = x + 280;
  // Copy [Enter] (Stormlight primary pill!)
  const copyW = 104;
  roundRectPath(ctx, ax, r2y + 1, copyW, 24, 4);
  ctx.fillStyle = copyPulse > 0.01 ? "#c6dfff" : PALETTE.stormlight;
  ctx.fill();
  drawVeilIcon(ctx, "copy", ax + 15, r2y + 13, 12.5, PALETTE.onStormlight);
  ctx.font = "600 11.5px 'IBM Plex Sans', sans-serif";
  ctx.fillStyle = PALETTE.onStormlight;
  ctx.fillText("Copy", ax + 26, r2y + 13.5);
  // Enter keycap
  roundRectPath(ctx, ax + 60, r2y + 5, 38, 16, 2.5);
  ctx.fillStyle = "rgba(11, 13, 18, 0.18)";
  ctx.fill();
  ctx.font = "500 9.5px 'IBM Plex Mono', monospace";
  ctx.textAlign = "center";
  ctx.fillStyle = PALETTE.onStormlight;
  ctx.fillText("Enter", ax + 79, r2y + 13.5);
  ctx.textAlign = "left";
  ax += copyW + 10;

  // Save ^S
  drawActionPill(ctx, ax, r2y + 1, "save", "Save", "^S", 82);
  ax += 88;
  // Pin ^P
  drawActionPill(ctx, ax, r2y + 1, "pin", "Pin", "^P", 74);
  ax += 80;
  // Syl ^I
  drawActionPill(ctx, ax, r2y + 1, "syl", "Syl", "^I", 74);
  ax += 84;
  // Close X
  drawVeilIcon(ctx, "close", ax + 8, r2y + 13, 13, "#9aa3b5");

  ctx.restore();
}

function drawActionPill(ctx, x, y, iconName, label, key, w) {
  drawVeilIcon(ctx, iconName, x + 9, y + 12, 12.5, "#dce1ec");
  ctx.font = "500 11.5px 'IBM Plex Sans', sans-serif";
  ctx.fillStyle = "#dce1ec";
  ctx.fillText(label, x + 20, y + 12.5);
  const kw = 22;
  roundRectPath(ctx, x + w - kw - 2, y + 4, kw, 16, 2.5);
  ctx.fillStyle = PALETTE.raised;
  ctx.fill();
  ctx.strokeStyle = PALETTE.border;
  ctx.lineWidth = 0.8;
  ctx.stroke();
  ctx.font = "500 9px 'IBM Plex Mono', monospace";
  ctx.textAlign = "center";
  ctx.fillStyle = "#8b93a5";
  ctx.fillText(key, x + w - kw / 2 - 2, y + 12.5);
  ctx.textAlign = "left";
}

// Draw clean precision pointer or crosshair cursor
function drawCursor(ctx, x, y, mode = "crosshair", alpha = 1) {
  if (alpha <= 0.01) return;
  ctx.save();
  ctx.globalAlpha = alpha;
  if (mode === "crosshair") {
    ctx.strokeStyle = "rgba(0,0,0,0.85)";
    ctx.lineWidth = 3.2;
    ctx.beginPath();
    ctx.moveTo(x - 11, y);
    ctx.lineTo(x + 11, y);
    ctx.moveTo(x, y - 11);
    ctx.lineTo(x, y + 11);
    ctx.stroke();

    ctx.strokeStyle = "#ffffff";
    ctx.lineWidth = 1.4;
    ctx.beginPath();
    ctx.moveTo(x - 10, y);
    ctx.lineTo(x + 10, y);
    ctx.moveTo(x, y - 10);
    ctx.lineTo(x, y + 10);
    ctx.stroke();

    ctx.fillStyle = PALETTE.stormlight;
    ctx.fillRect(x - 1, y - 1, 2, 2);
  } else {
    ctx.translate(x, y);
    ctx.shadowColor = "rgba(0,0,0,0.55)";
    ctx.shadowBlur = 6;
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(0, 17);
    ctx.lineTo(4.2, 13.2);
    ctx.lineTo(7.4, 19.5);
    ctx.lineTo(9.8, 18.2);
    ctx.lineTo(6.6, 12);
    ctx.lineTo(12, 11.4);
    ctx.closePath();
    ctx.fillStyle = "#f4f6fa";
    ctx.fill();
    ctx.strokeStyle = "#0b0d12";
    ctx.lineWidth = 1.4;
    ctx.stroke();
  }
  ctx.restore();
}

// Draw vector annotations at current animation time t (seconds)
export function drawAnnotations(ctx, baseCanvas, t, forceAll = false) {
  // 1. Destructive Redact (draws directly onto pixels first so vectors stay crisp above)
  const redactP = forceAll ? 1 : easeOutCubic((t - 12.45) / 0.55);
  if (redactP > 0.01) {
    const rx = 838;
    const ry = 248;
    const rw = 205 * redactP;
    const rh = 24;
    drawRealPixelate(ctx, baseCanvas, rx, ry, rw, rh, 6);
    if (!forceAll && t < 13.2) {
      ctx.save();
      ctx.strokeStyle = "rgba(156, 196, 255, 0.7)";
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 3]);
      ctx.strokeRect(rx, ry, rw, rh);
      ctx.restore();
    }
  }

  // 2. Highlighter (Yellow translucent sweep across `142 passed; 0 failed`)
  const hiP = forceAll ? 1 : easeOutCubic((t - 11.55) / 0.55);
  if (hiP > 0.01) {
    ctx.save();
    ctx.strokeStyle = "rgba(247, 209, 84, 0.36)";
    ctx.lineWidth = 17;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(756, 194);
    ctx.lineTo(lerp(756, 1084, hiP), 194);
    ctx.stroke();
    ctx.restore();
  }

  // 3. Stormlight Rect around test output block
  const rectP = forceAll ? 1 : easeOutCubic((t - 10.35) / 0.55);
  if (rectP > 0.01) {
    const rx = 746;
    const ry = 132;
    const rw = 368 * rectP;
    const rh = 82 * rectP;
    ctx.save();
    roundRectPath(ctx, rx, ry, rw, rh, 4);
    ctx.fillStyle = "rgba(156, 196, 255, 0.09)";
    ctx.fill();
    ctx.strokeStyle = PALETTE.stormlight;
    ctx.lineWidth = 2.5;
    ctx.stroke();
    ctx.restore();
  }

  // 4. Garnet Arrow pointing to `release_gpu_when_hidden()`
  const arrP = forceAll ? 1 : easeOutCubic((t - 8.92) / 0.55);
  if (arrP > 0.01) {
    const x0 = 264;
    const y0 = 360;
    const x1 = lerp(x0, 396, arrP);
    const y1 = lerp(y0, 498, arrP);
    drawVeilArrow(ctx, x0, y0, x1, y1, PALETTE.garnet, 3.6);
  }

  // 5. Freehand Verdigris curve cleanly under `100% untouched`
  const freeP = forceAll ? 1 : easeOutCubic((t - 14.25) / 0.62);
  if (freeP > 0.01) {
    const pts = [
      [482, 203],
      [508, 207],
      [536, 201],
      [564, 206],
      [592, 202],
    ];
    ctx.save();
    ctx.strokeStyle = PALETTE.verdigris;
    ctx.lineWidth = 3.2;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.beginPath();
    const totalSegs = pts.length - 1;
    const fIdx = freeP * totalSegs;
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 0; i < totalSegs; i++) {
      if (fIdx <= i) break;
      const segT = clamp01(fIdx - i);
      const nx = lerp(pts[i][0], pts[i + 1][0], segT);
      const ny = lerp(pts[i][1], pts[i + 1][1], segT);
      ctx.lineTo(nx, ny);
    }
    ctx.stroke();
    ctx.restore();
  }

  // 6. Inline Text pill ("Zero idle VRAM · 1:1")
  const txtP = forceAll ? 1 : easeOutBack((t - 13.52) / 0.36);
  if (txtP > 0.01) {
    ctx.save();
    const px = 414;
    const py = 532;
    ctx.translate(px, py);
    ctx.scale(0.85 + 0.15 * txtP, 0.85 + 0.15 * txtP);
    ctx.globalAlpha = clamp01((t - 13.52) / 0.2);
    if (forceAll) ctx.globalAlpha = 1;
    const label = "Zero idle VRAM · 1:1";
    ctx.font = "600 15px 'IBM Plex Sans', sans-serif";
    const tw = ctx.measureText(label).width;
    roundRectPath(ctx, -12, -15, tw + 24, 30, 5);
    ctx.fillStyle = "rgba(18, 21, 28, 0.92)";
    ctx.fill();
    ctx.strokeStyle = "rgba(156, 196, 255, 0.35)";
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.fillStyle = "#f2f4f8";
    ctx.textBaseline = "middle";
    ctx.fillText(label, 0, 0.5);
    ctx.restore();
  }

  // 7. Step 1 (Garnet) & Step 2 (Amber)
  const s1P = forceAll ? 1 : easeOutBack((t - 9.75) / 0.32);
  if (s1P > 0.01) {
    drawStepBadge(ctx, 260, 356, "1", PALETTE.garnet, "#f6f7fa", s1P);
  }
  const s2P = forceAll ? 1 : easeOutBack((t - 11.08) / 0.32);
  if (s2P > 0.01) {
    drawStepBadge(ctx, 1126, 134, "2", PALETTE.amber, "#0d0f14", s2P);
  }
}

function drawVeilArrow(ctx, x0, y0, x1, y1, color, width) {
  const dx = x1 - x0;
  const dy = y1 - y0;
  const len = Math.hypot(dx, dy);
  if (len < 4) return;
  const ang = Math.atan2(dy, dx);
  const headLen = Math.min(16, len * 0.4);
  const headW = 6.5;

  ctx.save();
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = width;
  ctx.lineCap = "round";

  ctx.beginPath();
  ctx.moveTo(x0, y0);
  ctx.lineTo(x1 - Math.cos(ang) * (headLen * 0.65), y1 - Math.sin(ang) * (headLen * 0.65));
  ctx.stroke();

  ctx.beginPath();
  ctx.moveTo(x1, y1);
  ctx.lineTo(
    x1 - Math.cos(ang) * headLen - Math.sin(ang) * headW,
    y1 - Math.sin(ang) * headLen + Math.cos(ang) * headW
  );
  ctx.lineTo(
    x1 - Math.cos(ang) * headLen + Math.sin(ang) * headW,
    y1 - Math.sin(ang) * headLen - Math.cos(ang) * headW
  );
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function drawStepBadge(ctx, x, y, num, bg, fg, scale) {
  ctx.save();
  ctx.translate(x, y);
  ctx.scale(scale, scale);
  ctx.shadowColor = "rgba(0,0,0,0.45)";
  ctx.shadowBlur = 10;
  ctx.beginPath();
  ctx.arc(0, 0, 14, 0, Math.PI * 2);
  ctx.fillStyle = bg;
  ctx.fill();
  ctx.font = "600 13px 'IBM Plex Sans', sans-serif";
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillStyle = fg;
  ctx.fillText(num, 0, 0.5);
  ctx.restore();
}

// Render the full live desktop + Veil overlay at time `t` (0..28s)
export function renderVeilDesktop(targetCanvas, baseCanvas, t) {
  const ctx = targetCanvas.getContext("2d");
  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.drawImage(baseCanvas, 0, 0);
  ctx.scale(DPR, DPR);

  // Before freeze (t < 2.86), show live desktop clean; subtle freeze flash at 2.86..3.15
  if (t < 2.86) {
    ctx.restore();
    return;
  }

  // After Act 4 lift (t > 17.5), desktop returns clean so Floating Pins hover above real desktop!
  if (t >= 17.8) {
    const dim = smoothstep(17.8, 19.2, t) * 0.22;
    if (dim > 0.005) {
      ctx.fillStyle = `rgba(0, 0, 0, ${dim})`;
      ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);
    }
    ctx.restore();
    return;
  }

  // Freeze veil fade-in
  const veilAlpha = smoothstep(2.86, 3.25, t) * 0.5;

  // Phase A: Idle + Window Snap + Loupe (2.86s .. 5.55s)
  if (t < 5.55) {
    const snapIn = smoothstep(3.75, 4.15, t);
    const snapOut = 1 - smoothstep(5.25, 5.52, t);
    const snapA = snapIn * snapOut;

    if (snapA > 0.01) {
      // Exact 4-quad veil around snapped Zed window!
      drawFourQuadVeil(ctx, ZED_WINDOW, veilAlpha * snapA);
      // Outside remaining when partially faded
      if (snapA < 0.99) {
        ctx.fillStyle = `rgba(0, 0, 0, ${veilAlpha * (1 - snapA)})`;
        ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);
      }
      // Dashed Stormlight border around Zed window
      ctx.save();
      ctx.globalAlpha = snapA;
      ctx.strokeStyle = PALETTE.stormlight;
      ctx.lineWidth = 1.5;
      ctx.setLineDash([6, 4]);
      ctx.strokeRect(ZED_WINDOW.x + 0.5, ZED_WINDOW.y + 0.5, ZED_WINDOW.w - 1, ZED_WINDOW.h - 1);
      ctx.setLineDash([]);

      // Exact Veil window-snap label pill (aligned right along Zed top edge so top-left chapter HUD stays unobstructed)
      const pillW = 356;
      const pillX = ZED_WINDOW.x + ZED_WINDOW.w - pillW;
      const pillY = ZED_WINDOW.y - 28;
      roundRectPath(ctx, pillX, pillY, pillW, 22, 4);
      ctx.fillStyle = PALETTE.surface;
      ctx.fill();
      ctx.strokeStyle = PALETTE.stormlight;
      ctx.lineWidth = 1;
      ctx.stroke();

      ctx.font = "500 10.5px 'IBM Plex Mono', monospace";
      ctx.textBaseline = "middle";
      ctx.fillStyle = PALETTE.ink;
      ctx.fillText("zed · veil/crates/veil/src/overlay.rs · 1/2", pillX + 9, pillY + 11.5);
      // [Click] keycap
      roundRectPath(ctx, pillX + pillW - 44, pillY + 3, 38, 16, 2.5);
      ctx.fillStyle = PALETTE.raised;
      ctx.fill();
      ctx.fillStyle = PALETTE.inkMuted;
      ctx.font = "500 9px 'IBM Plex Mono', monospace";
      ctx.textAlign = "center";
      ctx.fillText("Click", pillX + pillW - 25, pillY + 11.5);
      ctx.textAlign = "left";
      ctx.restore();
    } else {
      ctx.fillStyle = `rgba(0, 0, 0, ${veilAlpha})`;
      ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);
    }

    // Cursor glides across Zed onto vibrant syntax token (`release_gpu_when_hidden`) then to crop origin
    let curX = 640;
    let curY = 360;
    if (t < 4.8) {
      const p = easeInOutCubic((t - 3.3) / 1.4);
      curX = lerp(520, 396, p);
      curY = lerp(420, 488, p);
    } else {
      const p = easeInOutCubic((t - 4.8) / 0.72);
      curX = lerp(396, CROP_FINAL.x, p);
      curY = lerp(488, CROP_FINAL.y, p);
    }

    const loupeAlpha = smoothstep(3.45, 3.85, t) * (1 - smoothstep(5.25, 5.52, t));
    drawLoupe(ctx, baseCanvas, curX, curY, loupeAlpha);
    drawCursor(ctx, curX, curY, "crosshair", smoothstep(3.15, 3.4, t));
  } else {
    // Phase B: Drag selection (5.55..8.05) -> Selected + Annotate (8.05..17.8)
    const dragP = easeInOutCubic((t - 5.55) / 2.35);
    const crop = {
      x: CROP_FINAL.x,
      y: CROP_FINAL.y,
      w: Math.max(8, lerp(8, CROP_FINAL.w, dragP)),
      h: Math.max(8, lerp(8, CROP_FINAL.h, dragP)),
    };

    // Fade veil smoothly out during Clean Frame 3D lift (16.2..17.6)
    const overlayFade = 1 - smoothstep(16.1, 17.3, t);

    // 1. Draw annotations strictly inside crop (with real pixelate redact!)
    if (t >= 8.85) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(crop.x, crop.y, crop.w, crop.h);
      ctx.clip();
      drawAnnotations(ctx, baseCanvas, t, false);
      ctx.restore();
    }

    // 2. Exact 4-quad dark veil strictly OUTSIDE crop (pixels inside 100% untouched!)
    drawFourQuadVeil(ctx, crop, veilAlpha * overlayFade);

    // 3. Clean Frame preview dashed outer margin (`K` pressed at 15.25s)
    const frameOn = t >= 15.25;
    const frameP = smoothstep(15.25, 15.55, t) * overlayFade;
    if (frameP > 0.01) {
      const pad = 28;
      ctx.save();
      ctx.globalAlpha = frameP;
      ctx.strokeStyle = "rgba(156, 196, 255, 0.72)";
      ctx.lineWidth = 1.25;
      ctx.setLineDash([5, 4]);
      roundRectPath(ctx, crop.x - pad, crop.y - pad, crop.w + pad * 2, crop.h + pad * 2, 8);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.restore();
    }

    // 4. 1px Stormlight crop border + 8 crisp resize handles
    ctx.save();
    ctx.globalAlpha = overlayFade;
    ctx.strokeStyle = PALETTE.stormlight;
    ctx.lineWidth = 1.25;
    ctx.strokeRect(crop.x + 0.5, crop.y + 0.5, crop.w - 1, crop.h - 1);

    const handles = [
      [crop.x, crop.y],
      [crop.x + crop.w / 2, crop.y],
      [crop.x + crop.w, crop.y],
      [crop.x + crop.w, crop.y + crop.h / 2],
      [crop.x + crop.w, crop.y + crop.h],
      [crop.x + crop.w / 2, crop.y + crop.h],
      [crop.x, crop.y + crop.h],
      [crop.x, crop.y + crop.h / 2],
    ];
    for (const [hx, hy] of handles) {
      ctx.fillStyle = "#f2f4f8";
      ctx.strokeStyle = "#0b0d12";
      ctx.lineWidth = 1;
      ctx.fillRect(hx - 3.5, hy - 3.5, 7, 7);
      ctx.strokeRect(hx - 3.5, hy - 3.5, 7, 7);
    }

    // 5. Tabular-mono W x H dimension badge (updates to `936 × 484 · FRAME` on K)
    const badgeText = frameOn
      ? `${Math.round(crop.w)} × ${Math.round(crop.h)} · FRAME`
      : `${Math.round(crop.w)} × ${Math.round(crop.h)}`;
    ctx.font = "500 11px 'IBM Plex Mono', monospace";
    const bw = ctx.measureText(badgeText).width + 18;
    const bx = crop.x;
    const by = crop.y - 30;
    roundRectPath(ctx, bx, by, bw, 22, 4);
    ctx.fillStyle = PALETTE.surface;
    ctx.fill();
    ctx.strokeStyle = PALETTE.borderStrong;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.fillStyle = PALETTE.ink;
    ctx.textBaseline = "middle";
    ctx.fillText(badgeText, bx + 9, by + 11.5);
    ctx.restore();

    // 6. Floating two-row Veil toolbar springs in at t = 8.20s
    const barP = easeOutBack((t - 8.15) / 0.36);
    const barAlpha = clamp01((t - 8.15) / 0.22) * overlayFade;
    if (barAlpha > 0.01) {
      let activeTool = "arrow";
      let activeColorIdx = 0; // Garnet
      if (t >= 10.2 && t < 11.45) {
        activeTool = "rect";
        activeColorIdx = 4; // Stormlight
      } else if (t >= 11.45 && t < 12.35) {
        activeTool = "highlight";
        activeColorIdx = 2; // Yellow
      } else if (t >= 12.35 && t < 13.45) {
        activeTool = "redact";
        activeColorIdx = 4;
      } else if (t >= 13.45 && t < 14.15) {
        activeTool = "text";
        activeColorIdx = 5; // White
      } else if (t >= 14.15 && t < 15.15) {
        activeTool = "pen";
        activeColorIdx = 3; // Verdigris
      } else if (t >= 15.15) {
        activeTool = "arrow";
        activeColorIdx = 0;
      }
      const copyPulse = smoothstep(15.65, 15.82, t) * (1 - smoothstep(15.88, 16.05, t));
      const barY = lerp(crop.y + crop.h + 26, crop.y + crop.h + 14, clamp01(barP));
      drawToolbar(
        ctx,
        crop.x + crop.w / 2,
        barY,
        activeTool,
        activeColorIdx,
        frameOn,
        copyPulse,
        barAlpha
      );
    }

    // 7. Animated cursor following drag & annotation strokes
    let curX = crop.x + crop.w;
    let curY = crop.y + crop.h;
    let curMode = "crosshair";
    let curAlpha = overlayFade;

    if (t >= 5.55 && t < 8.15) {
      curX = crop.x + crop.w;
      curY = crop.y + crop.h;
      curMode = "crosshair";
      // Show live loupe while dragging too!
      drawLoupe(ctx, baseCanvas, curX, curY, (1 - smoothstep(7.85, 8.12, t)) * 0.92);
    } else if (t >= 8.15 && t < 15.8) {
      curMode = "pointer";
      if (t < 8.92) {
        const p = easeInOutCubic((t - 8.15) / 0.77);
        curX = lerp(crop.x + crop.w, 264, p);
        curY = lerp(crop.y + crop.h, 360, p);
      } else if (t < 9.55) {
        const p = easeOutCubic((t - 8.92) / 0.55);
        curX = lerp(264, 396, p);
        curY = lerp(360, 498, p);
      } else if (t < 10.35) {
        const p = easeInOutCubic((t - 9.55) / 0.8);
        curX = lerp(396, 746, p);
        curY = lerp(498, 132, p);
      } else if (t < 11.05) {
        const p = easeOutCubic((t - 10.35) / 0.55);
        curX = lerp(746, 746 + 368, p);
        curY = lerp(132, 132 + 82, p);
      } else if (t < 11.55) {
        const p = easeInOutCubic((t - 11.05) / 0.5);
        curX = lerp(1114, 756, p);
        curY = lerp(214, 194, p);
      } else if (t < 12.15) {
        const p = easeOutCubic((t - 11.55) / 0.55);
        curX = lerp(756, 1084, p);
        curY = 194;
      } else if (t < 12.45) {
        const p = easeInOutCubic((t - 12.15) / 0.3);
        curX = lerp(1084, 838, p);
        curY = lerp(194, 260, p);
      } else if (t < 13.05) {
        const p = easeOutCubic((t - 12.45) / 0.55);
        curX = lerp(838, 1043, p);
        curY = 260;
      } else if (t < 14.25) {
        const p = easeInOutCubic((t - 13.05) / 1.2);
        curX = lerp(1043, 482, p);
        curY = lerp(260, 203, p);
      } else if (t < 14.9) {
        const p = easeOutCubic((t - 14.25) / 0.62);
        curX = lerp(482, 592, p);
        curY = 204 + Math.sin(p * Math.PI * 4) * 2.5;
      } else {
        const p = easeInOutCubic((t - 14.9) / 0.85);
        curX = lerp(592, crop.x + crop.w / 2 - 4, p);
        curY = lerp(204, crop.y + crop.h + 68, p);
      }
    } else {
      curAlpha = 0;
    }

    drawCursor(ctx, curX, curY, curMode, curAlpha);
  }

  // Subtle freeze flash at t = 2.86..3.16
  if (t >= 2.86 && t < 3.18) {
    const flash = Math.sin(((t - 2.86) / 0.32) * Math.PI) * 0.28;
    ctx.fillStyle = `rgba(156, 196, 255, ${flash})`;
    ctx.fillRect(0, 0, LOGICAL_W, LOGICAL_H);
  }

  ctx.restore();
}

function drawFourQuadVeil(ctx, rect, alpha) {
  if (alpha <= 0.002) return;
  ctx.fillStyle = `rgba(0, 0, 0, ${alpha})`;
  // Top
  ctx.fillRect(0, 0, LOGICAL_W, Math.max(0, rect.y));
  // Bottom
  const bot = rect.y + rect.h;
  ctx.fillRect(0, bot, LOGICAL_W, Math.max(0, LOGICAL_H - bot));
  // Left
  ctx.fillRect(0, rect.y, Math.max(0, rect.x), rect.h);
  // Right
  const right = rect.x + rect.w;
  ctx.fillRect(right, rect.y, Math.max(0, LOGICAL_W - right), rect.h);
}

// Create high-DPI Clean Frame exported architectural card canvas (for 3D lift in Act 4!)
export function createCleanFrameCanvas(baseCanvas) {
  const pad = 42;
  const w = CROP_FINAL.w + pad * 2;
  const h = CROP_FINAL.h + pad * 2;
  const canvas = document.createElement("canvas");
  canvas.width = w * DPR;
  canvas.height = h * DPR;
  const ctx = canvas.getContext("2d");
  ctx.scale(DPR, DPR);

  // Subtle obsidian studio backdrop gradient (Fabrials Clean Frame — refined lift contrast)
  const grad = ctx.createLinearGradient(0, 0, w, h);
  grad.addColorStop(0, "#1c2231");
  grad.addColorStop(0.5, "#141925");
  grad.addColorStop(1, "#0f131d");
  roundRectPath(ctx, 0, 0, w, h, 14);
  ctx.fillStyle = grad;
  ctx.fill();

  // Hairline architectural outer rim
  roundRectPath(ctx, 0.75, 0.75, w - 1.5, h - 1.5, 14);
  ctx.strokeStyle = "rgba(156, 196, 255, 0.44)";
  ctx.lineWidth = 1.6;
  ctx.stroke();

  // Inner screenshot drop shadow
  ctx.save();
  ctx.shadowColor = "rgba(0, 0, 0, 0.65)";
  ctx.shadowBlur = 28;
  ctx.shadowOffsetY = 12;
  roundRectPath(ctx, pad, pad, CROP_FINAL.w, CROP_FINAL.h, 8);
  ctx.fillStyle = "#0b0d12";
  ctx.fill();
  ctx.restore();

  // Clip inner screenshot + all committed annotations (1:1 parity!)
  ctx.save();
  roundRectPath(ctx, pad, pad, CROP_FINAL.w, CROP_FINAL.h, 8);
  ctx.clip();
  ctx.drawImage(
    baseCanvas,
    CROP_FINAL.x * DPR,
    CROP_FINAL.y * DPR,
    CROP_FINAL.w * DPR,
    CROP_FINAL.h * DPR,
    pad,
    pad,
    CROP_FINAL.w,
    CROP_FINAL.h
  );
  ctx.translate(pad - CROP_FINAL.x, pad - CROP_FINAL.y);
  drawAnnotations(ctx, baseCanvas, 20.0, true);
  ctx.restore();

  // Crisp inner screenshot 1px border
  roundRectPath(ctx, pad + 0.5, pad + 0.5, CROP_FINAL.w - 1, CROP_FINAL.h - 1, 8);
  ctx.strokeStyle = "rgba(255, 255, 255, 0.14)";
  ctx.lineWidth = 1;
  ctx.stroke();

  // Subtle corner watermark / dimension meta in Clean Frame footer margin
  ctx.font = "500 10px 'IBM Plex Mono', monospace";
  ctx.fillStyle = "rgba(156, 196, 255, 0.55)";
  ctx.textBaseline = "middle";
  ctx.fillText("VEIL  ·  CLEAN FRAME  ·  1:1 PNG", pad, h - 20);
  ctx.textAlign = "right";
  ctx.fillStyle = "rgba(242, 244, 248, 0.42)";
  ctx.fillText(`${CROP_FINAL.w} × ${CROP_FINAL.h}`, w - pad, h - 20);

  return canvas;
}

// Create Floating Pin canvas (hero pin or ghost click-through pin for Act 5)
export function createPinCanvas(baseCanvas, cropRect, opts = {}) {
  const { zoomLabel = "125%", opacityLabel = "100%", ghost = false, annotated = false } = opts;
  const w = cropRect.w;
  const h = cropRect.h;
  const canvas = document.createElement("canvas");
  canvas.width = w * DPR;
  canvas.height = h * DPR;
  const ctx = canvas.getContext("2d");
  ctx.scale(DPR, DPR);

  roundRectPath(ctx, 0, 0, w, h, 8);
  ctx.save();
  ctx.clip();
  ctx.drawImage(
    baseCanvas,
    cropRect.x * DPR,
    cropRect.y * DPR,
    w * DPR,
    h * DPR,
    0,
    0,
    w,
    h
  );
  if (annotated) {
    ctx.translate(-cropRect.x, -cropRect.y);
    drawAnnotations(ctx, baseCanvas, 20.0, true);
  }
  ctx.restore();

  // Stormlight pin border
  roundRectPath(ctx, 1, 1, w - 2, h - 2, 8);
  ctx.strokeStyle = ghost ? "rgba(156, 196, 255, 0.5)" : PALETTE.stormlight;
  ctx.lineWidth = 1.6;
  if (ghost) ctx.setLineDash([6, 4]);
  ctx.stroke();
  ctx.setLineDash([]);

  // Veil's exact top-left floating pin HUD pill matching crates/veil/src/pin.rs:
  // `{zoom}% · {opacity}%` + Rotate, Ghost (Stormlight when active), Copy, Close
  const hudText = `${zoomLabel} · ${opacityLabel}`;
  ctx.font = "500 11px 'IBM Plex Mono', monospace";
  const textW = ctx.measureText(hudText).width;
  const pillW = Math.round(textW + 104);
  const pillH = 26;
  roundRectPath(ctx, 8, 8, pillW, pillH, 5);
  ctx.fillStyle = "rgba(18, 21, 28, 0.94)";
  ctx.fill();
  ctx.strokeStyle = ghost ? "rgba(156, 196, 255, 0.65)" : PALETTE.borderStrong;
  ctx.lineWidth = 1;
  ctx.stroke();

  ctx.textBaseline = "middle";
  ctx.fillStyle = PALETTE.ink;
  ctx.fillText(hudText, 16, 21.5);

  const iconStart = Math.round(28 + textW);
  drawVeilIcon(ctx, "rotate", iconStart, 21, 11.5, "#8b93a5");
  drawVeilIcon(ctx, "ghost", iconStart + 21, 21, 11.5, ghost ? PALETTE.stormlight : "#8b93a5");
  drawVeilIcon(ctx, "copy", iconStart + 42, 21, 11.5, "#8b93a5");
  drawVeilIcon(ctx, "close", iconStart + 63, 21, 11.5, "#8b93a5");

  return canvas;
}

// Render Veil's exact post-capture toast (`veil-toast`) with the REAL Clean Frame thumbnail!
export function drawVeilToast(ctx, thumbCanvas, x, y, w, h, alpha) {
  if (alpha <= 0.01) return;
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.shadowColor = "rgba(0, 0, 0, 0.65)";
  ctx.shadowBlur = 28;
  ctx.shadowOffsetY = 10;
  roundRectPath(ctx, x, y, w, h, 9);
  ctx.fillStyle = "#12151c";
  ctx.fill();
  ctx.restore();

  ctx.save();
  ctx.globalAlpha = alpha;
  roundRectPath(ctx, x, y, w, h, 9);
  ctx.strokeStyle = "rgba(156, 196, 255, 0.36)";
  ctx.lineWidth = 1.4;
  ctx.stroke();

  // Thumbnail box (matches toast.rs 52x52 scaled)
  const pad = 14;
  const thumbH = h - pad * 2;
  const thumbW = Math.round(thumbH * 1.42);
  roundRectPath(ctx, x + pad, y + pad, thumbW, thumbH, 5);
  ctx.fillStyle = "#0b0d12";
  ctx.fill();
  ctx.save();
  roundRectPath(ctx, x + pad, y + pad, thumbW, thumbH, 5);
  ctx.clip();
  ctx.drawImage(thumbCanvas, x + pad, y + pad, thumbW, thumbH);
  ctx.restore();
  roundRectPath(ctx, x + pad, y + pad, thumbW, thumbH, 5);
  ctx.strokeStyle = "rgba(255,255,255,0.14)";
  ctx.lineWidth = 1;
  ctx.stroke();

  // Title + subtitle
  const tx = x + pad + thumbW + 16;
  ctx.font = "600 18px 'IBM Plex Sans', sans-serif";
  ctx.textBaseline = "middle";
  ctx.textAlign = "left";
  ctx.fillStyle = "#f2f4f8";
  ctx.fillText(`Copied ${CROP_FINAL.w} × ${CROP_FINAL.h}`, tx, y + h * 0.36);

  ctx.font = "400 13.5px 'IBM Plex Mono', monospace";
  ctx.fillStyle = "#8b93a5";
  ctx.fillText("Clean Frame PNG on clipboard", tx, y + h * 0.67);

  // Quick [Pin] button
  const btnW = 78;
  const btnH = 38;
  const bx = x + w - 42 - btnW;
  const by = y + (h - btnH) / 2;
  roundRectPath(ctx, bx, by, btnW, btnH, 6);
  ctx.fillStyle = "#181d27";
  ctx.fill();
  ctx.strokeStyle = "rgba(255,255,255,0.14)";
  ctx.lineWidth = 1;
  ctx.stroke();

  ctx.font = "500 14.5px 'IBM Plex Sans', sans-serif";
  ctx.textAlign = "center";
  ctx.fillStyle = "#edf1f8";
  ctx.fillText("Pin", bx + btnW / 2, by + btnH / 2 + 0.5);

  // Close X
  const cx = x + w - 24;
  const cy = y + h / 2;
  ctx.strokeStyle = "#8b93a5";
  ctx.lineWidth = 1.6;
  ctx.beginPath();
  ctx.moveTo(cx - 5, cy - 5);
  ctx.lineTo(cx + 5, cy + 5);
  ctx.moveTo(cx + 5, cy - 5);
  ctx.lineTo(cx - 5, cy + 5);
  ctx.stroke();

  ctx.restore();
}
