// Procedural sound design for Veil X.com promo video (28.0s, 48kHz stereo WAV).
// Minimal, tactile, obsidian-modern UI foley + gentle harmonic pad.

import { writeFileSync, mkdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const OUT_PATH = join(__dirname, "out", "audio.wav");

const SAMPLE_RATE = 48000;
const DURATION = 28.0;
const TOTAL_SAMPLES = Math.floor(SAMPLE_RATE * DURATION);

const left = new Float32Array(TOTAL_SAMPLES);
const right = new Float32Array(TOTAL_SAMPLES);

// Deterministic PRNG for clean noise bursts (shutter & air whooshes)
let seed = 0x5645494c; // "VEIL"
function rand() {
  seed = (seed * 1664525 + 1013904223) >>> 0;
  return (seed / 0xffffffff) * 2 - 1;
}

function addSample(idx, l, r) {
  if (idx >= 0 && idx < TOTAL_SAMPLES) {
    left[idx] += l;
    right[idx] += r;
  }
}

// 1. Subtle obsidian ambient bed (A minor 9th harmonic shimmer + gentle pulse)
function synthBed() {
  const freqs = [110.0, 164.81, 220.0, 261.63, 329.63, 493.88]; // A2 E3 A3 C4 E4 B4
  const gains = [0.055, 0.032, 0.028, 0.022, 0.018, 0.012];
  const detune = [0.0, 0.35, -0.25, 0.4, -0.3, 0.5];

  for (let i = 0; i < TOTAL_SAMPLES; i++) {
    const t = i / SAMPLE_RATE;
    // Overall fade-in (0..1.4s) and smooth tail fade-out (26.4..28.0s)
    const fadeIn = Math.min(1, t / 1.4);
    const fadeOut = t > 26.2 ? Math.max(0, 1 - (t - 26.2) / 1.8) : 1;
    // Gentle rhythmic breathing pulse (~120 BPM half-note = 1.0s)
    const pulse = 0.84 + 0.16 * Math.sin(t * Math.PI * 2 * 0.5 - Math.PI / 2);
    // Lift slightly during middle acts, calm down for outro
    const actLift = t > 3.2 && t < 23.2 ? 1.08 : 0.92;
    const env = fadeIn * fadeIn * fadeOut * fadeOut * pulse * actLift;

    let sL = 0;
    let sR = 0;
    for (let k = 0; k < freqs.length; k++) {
      const f = freqs[k];
      const wL = Math.sin(2 * Math.PI * (f + detune[k] * 0.5) * t);
      const wR = Math.sin(2 * Math.PI * (f - detune[k] * 0.5) * t + 0.4 * k);
      sL += wL * gains[k];
      sR += wR * gains[k];
    }
    // Subtle sub-octave heartbeat at 55 Hz during active demo
    const subEnv = t > 3.0 && t < 25.5 ? Math.min(1, (t - 3.0) / 0.8) * Math.min(1, (25.5 - t) / 1.0) : 0;
    const sub = Math.sin(2 * Math.PI * 55.0 * t) * 0.045 * subEnv;

    left[i] += (sL + sub) * env;
    right[i] += (sR + sub) * env;
  }
}

// 2. Crisp tactile UI click / keycap tick
function addTick(timeSec, freq = 1450, amp = 0.22, pan = 0) {
  const start = Math.floor(timeSec * SAMPLE_RATE);
  const len = Math.floor(SAMPLE_RATE * 0.045);
  const gL = Math.cos(((pan + 1) * Math.PI) / 4);
  const gR = Math.sin(((pan + 1) * Math.PI) / 4);
  for (let i = 0; i < len; i++) {
    const t = i / SAMPLE_RATE;
    const env = Math.exp(-t * 145);
    const body = Math.sin(2 * Math.PI * freq * t * Math.exp(-t * 14));
    const snap = Math.sin(2 * Math.PI * (freq * 2.4) * t) * Math.exp(-t * 320) * 0.5;
    const v = (body + snap) * env * amp;
    addSample(start + i, v * gL, v * gR);
  }
}

// 3. Mechanical precision camera shutter ("FREEZE!")
function addShutter(timeSec, amp = 0.42) {
  const start = Math.floor(timeSec * SAMPLE_RATE);
  const len = Math.floor(SAMPLE_RATE * 0.16);
  let lp = 0;
  for (let i = 0; i < len; i++) {
    const t = i / SAMPLE_RATE;
    // Double transient: curtain open (0ms) + curtain lock (32ms)
    const e1 = Math.exp(-t * 160);
    const e2 = t > 0.032 ? Math.exp(-(t - 0.032) * 190) * 0.85 : 0;
    const n = rand();
    lp = lp * 0.65 + n * 0.35;
    const click = (lp * 0.7 + n * 0.3) * (e1 + e2);
    const metal = Math.sin(2 * Math.PI * 1920 * t) * e1 * 0.22 + Math.sin(2 * Math.PI * 2680 * t) * e2 * 0.18;
    const thump = Math.sin(2 * Math.PI * 115 * t) * Math.exp(-t * 42) * 0.5;
    const v = (click + metal + thump) * amp;
    addSample(start + i, v, v * 0.96);
  }
}

// 4. Clean crystalline chime (Clean Frame / Toast / Outro resolve)
function addChime(timeSec, notes = [440, 659.25, 880], amp = 0.16, decay = 3.2) {
  const start = Math.floor(timeSec * SAMPLE_RATE);
  const len = Math.floor(SAMPLE_RATE * 1.9);
  for (let i = 0; i < len; i++) {
    const t = i / SAMPLE_RATE;
    const attack = Math.min(1, t / 0.012);
    const env = attack * Math.exp(-t * decay);
    let sL = 0;
    let sR = 0;
    for (let k = 0; k < notes.length; k++) {
      const f = notes[k];
      const stagger = k * 0.028;
      if (t < stagger) continue;
      const dt = t - stagger;
      const e = Math.min(1, dt / 0.01) * Math.exp(-dt * decay);
      const tone = Math.sin(2 * Math.PI * f * dt) + 0.18 * Math.sin(2 * Math.PI * f * 2 * dt) * Math.exp(-dt * 6);
      const pan = notes.length > 1 ? (k / (notes.length - 1)) * 0.6 - 0.3 : 0;
      sL += tone * e * (0.7 - pan * 0.3);
      sR += tone * e * (0.7 + pan * 0.3);
    }
    addSample(start + i, sL * amp, sR * amp);
  }
}

// 5. Smooth airy 3D camera whoosh
function addWhoosh(timeSec, dur = 0.55, amp = 0.15) {
  const start = Math.floor(timeSec * SAMPLE_RATE);
  const len = Math.floor(SAMPLE_RATE * dur);
  let lp1 = 0;
  let lp2 = 0;
  for (let i = 0; i < len; i++) {
    const u = i / len;
    const env = Math.sin(Math.PI * u) ** 1.8;
    const cutoff = 0.04 + 0.24 * Math.sin(Math.PI * u);
    const n = rand();
    lp1 += cutoff * (n - lp1);
    lp2 += cutoff * (lp1 - lp2);
    const v = lp2 * env * amp;
    addSample(start + i, v * (0.85 + 0.15 * u), v * (1.0 - 0.15 * u));
  }
}

// 6. Subtle redact scrub texture
function addRedactBurst(timeSec, dur = 0.42, amp = 0.14) {
  const start = Math.floor(timeSec * SAMPLE_RATE);
  const steps = 7;
  for (let k = 0; k < steps; k++) {
    addTick(timeSec + (k / steps) * dur, 620 + k * 75, amp * 0.65, -0.2 + (k / steps) * 0.4);
  }
}

// Assemble full score synced to exact storyboard timestamps
synthBed();

// Act 1: Brand reveal brackets snap + shutter freeze
addChime(0.22, [220, 329.63, 493.88], 0.14, 2.4);
addWhoosh(2.55, 0.5, 0.14);
addShutter(2.86, 0.44);

// Act 2: Window snap hover + loupe + drag release
addTick(4.05, 1180, 0.18, -0.25);
addTick(5.35, 1340, 0.16, 0.1);
addTick(8.10, 960, 0.22, 0.0);

// Act 3: Toolbar pops in & annotation tools draw
addTick(8.35, 1650, 0.18, 0.0);   // Toolbar appear
addTick(8.90, 1480, 0.17, -0.3);  // Arrow tool
addTick(9.85, 1780, 0.15, -0.2);  // Step 1
addTick(10.35, 1380, 0.17, 0.0);  // Rect tool
addTick(11.15, 1880, 0.15, 0.15); // Step 2
addTick(11.60, 1520, 0.14, 0.25); // Highlighter
addRedactBurst(12.55, 0.45, 0.16); // Destructive Redact pixelate
addTick(13.55, 1620, 0.18, 0.0);  // Text badge
addTick(14.35, 1420, 0.15, -0.15); // Freehand

// Act 4: Clean Frame [K] + Copy [Enter] + Toast
addTick(15.25, 1850, 0.22, 0.0);
addWhoosh(15.40, 0.6, 0.16);
addChime(15.65, [440, 554.37, 659.25, 880], 0.15, 2.5);
addTick(17.15, 1720, 0.20, 0.35);
addChime(17.25, [523.25, 659.25, 783.99], 0.12, 3.8);

// Act 5: Floating Pins 3D orbit + zoom + ghost click-through
addWhoosh(19.10, 0.65, 0.17);
addTick(20.15, 1320, 0.16, -0.15);
addTick(21.40, 1080, 0.18, 0.25);

// Act 6: Architecture bento reveal
addWhoosh(22.90, 0.55, 0.15);
addTick(23.25, 1240, 0.14, -0.3);
addTick(23.50, 1380, 0.14, -0.1);
addTick(23.75, 1520, 0.14, 0.1);
addTick(24.00, 1660, 0.14, 0.3);

// Act 7: Outro hero lockup resolve
addWhoosh(25.45, 0.6, 0.14);
addChime(25.68, [220, 329.63, 440, 659.25, 987.77], 0.17, 1.5);

// Soft-clip master limiter + normalize to -1.5 dBFS peak
let peak = 0;
for (let i = 0; i < TOTAL_SAMPLES; i++) {
  left[i] = Math.tanh(left[i] * 1.15);
  right[i] = Math.tanh(right[i] * 1.15);
  const a = Math.max(Math.abs(left[i]), Math.abs(right[i]));
  if (a > peak) peak = a;
}
const norm = peak > 0.001 ? 0.82 / peak : 1.0;

// Encode 16-bit PCM Stereo WAV
const dataBytes = TOTAL_SAMPLES * 4;
const buf = Buffer.alloc(44 + dataBytes);
buf.write("RIFF", 0);
buf.writeUInt32LE(36 + dataBytes, 4);
buf.write("WAVE", 8);
buf.write("fmt ", 12);
buf.writeUInt32LE(16, 16);
buf.writeUInt16LE(1, 20); // PCM
buf.writeUInt16LE(2, 22); // Stereo
buf.writeUInt32LE(SAMPLE_RATE, 24);
buf.writeUInt32LE(SAMPLE_RATE * 4, 28);
buf.writeUInt16LE(4, 32);
buf.writeUInt16LE(16, 34);
buf.write("data", 36);
buf.writeUInt32LE(dataBytes, 40);

let offset = 44;
for (let i = 0; i < TOTAL_SAMPLES; i++) {
  const l = Math.max(-1, Math.min(1, left[i] * norm));
  const r = Math.max(-1, Math.min(1, right[i] * norm));
  buf.writeInt16LE(Math.round(l * 32767), offset);
  buf.writeInt16LE(Math.round(r * 32767), offset + 2);
  offset += 4;
}

mkdirSync(dirname(OUT_PATH), { recursive: true });
writeFileSync(OUT_PATH, buf);
console.log(`Audio synthesized: ${OUT_PATH} (${(buf.length / 1024 / 1024).toFixed(2)} MB, ${DURATION}s)`);
