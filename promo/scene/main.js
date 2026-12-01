import * as THREE from "/node_modules/three/build/three.module.js";
import {
  LOGICAL_W,
  LOGICAL_H,
  DPR,
  PALETTE,
  CROP_FINAL,
  METRICS_WINDOW,
  clamp01,
  smoothstep,
  easeOutCubic,
  easeOutQuint,
  easeInOutCubic,
  easeOutBack,
  lerp,
  roundRectPath,
  drawVeilMark,
  createBaseDesktopCanvas,
  renderVeilDesktop,
  createCleanFrameCanvas,
  createPinCanvas,
  drawVeilToast,
} from "./desktop.js";

const WIDTH = 1920;
const HEIGHT = 1080;
const FPS = 60;
const TOTAL_FRAMES = 28 * FPS; // 1680 frames = 28.0s

function loadImage(src) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = src;
  });
}

async function boot() {
  // Wait for IBM Plex fonts to be fully loaded before drawing anything!
  await document.fonts.ready;

  const [settingsImg, toastImg] = await Promise.all([
    loadImage("/assets/settings-dark.png"),
    loadImage("/assets/toast-copied.png"),
  ]);

  // ---- 1. Three.js WebGL Renderer ----
  const glCanvas = document.getElementById("gl");
  const renderer = new THREE.WebGLRenderer({
    canvas: glCanvas,
    antialias: true,
    alpha: false,
    preserveDrawingBuffer: true,
    powerPreference: "high-performance",
  });
  renderer.setSize(WIDTH, HEIGHT, false);
  renderer.setPixelRatio(1);
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.06;

  const scene = new THREE.Scene();
  scene.background = new THREE.Color("#06070b");
  scene.fog = new THREE.FogExp2("#06070b", 0.022);

  const camera = new THREE.PerspectiveCamera(34, WIDTH / HEIGHT, 0.1, 120);
  camera.position.set(0, 0.3, 18.5);
  camera.lookAt(0, 0, 0);

  // Subtle architectural lighting
  const amb = new THREE.AmbientLight(0xdce8ff, 1.35);
  scene.add(amb);

  const keyLight = new THREE.DirectionalLight(0x9cc4ff, 1.15);
  keyLight.position.set(7, 10, 12);
  scene.add(keyLight);

  const rimLight = new THREE.DirectionalLight(0x4f78c4, 0.8);
  rimLight.position.set(-10, -4, 6);
  scene.add(rimLight);

  // ---- 2. Architectural 3D Stage (Grid + Calibration Reticle + Motes) ----
  const stageGroup = new THREE.Group();
  scene.add(stageGroup);

  // Subtle floor grid
  const gridHelper = new THREE.GridHelper(64, 48, 0x2a3b59, 0x131926);
  gridHelper.position.set(0, -5.8, -4);
  gridHelper.material.transparent = true;
  gridHelper.material.opacity = 0.42;
  stageGroup.add(gridHelper);

  // Back wall fine coordinate lines
  const backGrid = new THREE.GridHelper(56, 36, 0x22304a, 0x101520);
  backGrid.rotation.x = Math.PI / 2;
  backGrid.position.set(0, 0, -10.5);
  backGrid.material.transparent = true;
  backGrid.material.opacity = 0.25;
  stageGroup.add(backGrid);

  // Floating subtle Stormlight dust motes
  const moteCount = 140;
  const motePos = new Float32Array(moteCount * 3);
  let seed = 0x1337beef;
  const rand = () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 0xffffffff;
  };
  for (let i = 0; i < moteCount; i++) {
    motePos[i * 3 + 0] = (rand() - 0.5) * 32;
    motePos[i * 3 + 1] = (rand() - 0.5) * 18;
    motePos[i * 3 + 2] = (rand() - 0.5) * 14 - 2;
  }
  const moteGeo = new THREE.BufferGeometry();
  moteGeo.setAttribute("position", new THREE.BufferAttribute(motePos, 3));
  const moteMat = new THREE.PointsMaterial({
    color: 0x9cc4ff,
    size: 0.055,
    transparent: true,
    opacity: 0.42,
    depthWrite: false,
  });
  const motes = new THREE.Points(moteGeo, moteMat);
  stageGroup.add(motes);

  // ---- 3. Live High-DPI Desktop 3D Display ----
  const baseDesktopCanvas = createBaseDesktopCanvas();
  const liveDesktopCanvas = document.createElement("canvas");
  liveDesktopCanvas.width = LOGICAL_W * DPR;
  liveDesktopCanvas.height = LOGICAL_H * DPR;
  renderVeilDesktop(liveDesktopCanvas, baseDesktopCanvas, 0);

  const desktopTex = new THREE.CanvasTexture(liveDesktopCanvas);
  desktopTex.colorSpace = THREE.SRGBColorSpace;
  desktopTex.anisotropy = renderer.capabilities.getMaxAnisotropy();
  desktopTex.minFilter = THREE.LinearMipmapLinearFilter;
  desktopTex.magFilter = THREE.LinearFilter;

  const DESK_W = 16.0;
  const DESK_H = 9.0;

  const desktopGroup = new THREE.Group();
  scene.add(desktopGroup);

  // Obsidian chassis bezel behind desktop screen
  const chassisGeo = new THREE.BoxGeometry(DESK_W + 0.24, DESK_H + 0.24, 0.18);
  const chassisMat = new THREE.MeshStandardMaterial({
    color: 0x10141c,
    roughness: 0.42,
    metalness: 0.65,
  });
  const chassisMesh = new THREE.Mesh(chassisGeo, chassisMat);
  chassisMesh.position.z = -0.11;
  desktopGroup.add(chassisMesh);

  // Subtle glowing hairline frame around chassis
  const rimEdges = new THREE.EdgesGeometry(new THREE.BoxGeometry(DESK_W + 0.26, DESK_H + 0.26, 0.19));
  const rimLine = new THREE.LineSegments(
    rimEdges,
    new THREE.LineBasicMaterial({ color: 0x9cc4ff, transparent: true, opacity: 0.24 })
  );
  rimLine.position.z = -0.11;
  desktopGroup.add(rimLine);

  // Main Desktop Plane (unlit crisp Shader/Basic so colors are 1:1 faithful!)
  const screenGeo = new THREE.PlaneGeometry(DESK_W, DESK_H);
  const screenMat = new THREE.MeshBasicMaterial({
    map: desktopTex,
    transparent: true,
    opacity: 1,
  });
  const screenMesh = new THREE.Mesh(screenGeo, screenMat);
  desktopGroup.add(screenMesh);

  // ---- 4. Clean Frame 3D Card (lifts off crop in Act 4!) ----
  const cleanFrameCanvas = createCleanFrameCanvas(baseDesktopCanvas);
  const cleanFrameTex = new THREE.CanvasTexture(cleanFrameCanvas);
  cleanFrameTex.colorSpace = THREE.SRGBColorSpace;
  cleanFrameTex.anisotropy = renderer.capabilities.getMaxAnisotropy();

  const cfAspect = cleanFrameCanvas.width / cleanFrameCanvas.height;
  const cfW = 11.4;
  const cfH = cfW / cfAspect;

  const cleanFrameGroup = new THREE.Group();
  cleanFrameGroup.visible = false;
  scene.add(cleanFrameGroup);

  // Soft shadow quad behind Clean Frame
  const cfShadowMat = new THREE.MeshBasicMaterial({
    color: 0x000000,
    transparent: true,
    opacity: 0.6,
    depthWrite: false,
  });
  const cfShadow = new THREE.Mesh(new THREE.PlaneGeometry(cfW * 1.06, cfH * 1.08), cfShadowMat);
  cfShadow.position.set(0.12, -0.22, -0.35);
  cleanFrameGroup.add(cfShadow);

  // Clean Frame card with animated diagonal specular sheen shader
  const cleanFrameMat = new THREE.ShaderMaterial({
    transparent: true,
    uniforms: {
      uMap: { value: cleanFrameTex },
      uOpacity: { value: 1.0 },
      uSweep: { value: -0.6 },
    },
    vertexShader: `
      varying vec2 vUv;
      void main() {
        vUv = uv;
        gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0);
      }
    `,
    fragmentShader: `
      uniform sampler2D uMap;
      uniform float uOpacity;
      uniform float uSweep;
      varying vec2 vUv;
      void main() {
        vec4 tex = texture2D(uMap, vUv);
        // Diagonal crisp specular light sweep
        float diag = (vUv.x * 0.72 + (1.0 - vUv.y) * 0.28);
        float band = exp(-pow((diag - uSweep) * 9.5, 2.0)) * 0.22;
        vec3 col = tex.rgb + vec3(0.61, 0.77, 1.0) * band;
        gl_FragColor = vec4(col, tex.a * uOpacity);
      }
    `,
  });
  const cleanFrameMesh = new THREE.Mesh(new THREE.PlaneGeometry(cfW, cfH), cleanFrameMat);
  cleanFrameGroup.add(cleanFrameMesh);

  // ---- 5. Floating Pins 3D Group (Act 5) ----
  const pin1Crop = { x: 210, y: 120, w: 610, h: 454 };
  const pin1Canvas = createPinCanvas(baseDesktopCanvas, pin1Crop, {
    zoomLabel: "125%",
    opacityLabel: "100%",
    ghost: false,
    annotated: true,
  });
  const pin1Tex = new THREE.CanvasTexture(pin1Canvas);
  pin1Tex.colorSpace = THREE.SRGBColorSpace;
  pin1Tex.anisotropy = renderer.capabilities.getMaxAnisotropy();

  const pin2Crop = { x: 734, y: 52, w: 500, h: 286 };
  const pin2Canvas = createPinCanvas(baseDesktopCanvas, pin2Crop, {
    zoomLabel: "100%",
    opacityLabel: "45%",
    ghost: true,
    annotated: false,
  });
  const pin2Tex = new THREE.CanvasTexture(pin2Canvas);
  pin2Tex.colorSpace = THREE.SRGBColorSpace;
  pin2Tex.anisotropy = renderer.capabilities.getMaxAnisotropy();

  const pinsGroup = new THREE.Group();
  pinsGroup.visible = false;
  scene.add(pinsGroup);

  const p1W = 6.9;
  const p1H = p1W * (pin1Crop.h / pin1Crop.w);
  const pin1Wrap = new THREE.Group();
  const pin1Shadow = new THREE.Mesh(
    new THREE.PlaneGeometry(p1W * 1.04, p1H * 1.05),
    new THREE.MeshBasicMaterial({ color: 0x000000, transparent: true, opacity: 0.6, depthWrite: false })
  );
  pin1Shadow.position.set(0.18, -0.25, -0.4);
  pin1Wrap.add(pin1Shadow);
  const pin1Mat = new THREE.MeshBasicMaterial({ map: pin1Tex, transparent: true, opacity: 1 });
  const pin1Mesh = new THREE.Mesh(new THREE.PlaneGeometry(p1W, p1H), pin1Mat);
  pin1Wrap.add(pin1Mesh);
  pinsGroup.add(pin1Wrap);

  const p2W = 5.9;
  const p2H = p2W * (pin2Crop.h / pin2Crop.w);
  const pin2Wrap = new THREE.Group();
  const pin2Shadow = new THREE.Mesh(
    new THREE.PlaneGeometry(p2W * 1.04, p2H * 1.06),
    new THREE.MeshBasicMaterial({ color: 0x000000, transparent: true, opacity: 0.34, depthWrite: false })
  );
  pin2Shadow.position.set(0.14, -0.18, -0.35);
  pin2Wrap.add(pin2Shadow);
  const pin2Mat = new THREE.MeshBasicMaterial({ map: pin2Tex, transparent: true, opacity: 1 });
  const pin2Mesh = new THREE.Mesh(new THREE.PlaneGeometry(p2W, p2H), pin2Mat);
  pin2Wrap.add(pin2Mesh);
  pinsGroup.add(pin2Wrap);

  // ---- 6. Real Veil Settings 3D Card (Act 6) ----
  const settingsTex = new THREE.Texture(settingsImg);
  settingsTex.needsUpdate = true;
  settingsTex.colorSpace = THREE.SRGBColorSpace;
  settingsTex.anisotropy = renderer.capabilities.getMaxAnisotropy();

  const settingsGroup = new THREE.Group();
  settingsGroup.visible = false;
  scene.add(settingsGroup);

  const setAspect = settingsImg.width / settingsImg.height;
  const setH = 6.6;
  const setW = setH * setAspect;
  const setFrame = new THREE.Mesh(
    new THREE.BoxGeometry(setW + 0.14, setH + 0.14, 0.1),
    new THREE.MeshStandardMaterial({ color: 0x141822, roughness: 0.4, metalness: 0.6 })
  );
  setFrame.position.z = -0.07;
  settingsGroup.add(setFrame);
  const setRim = new THREE.LineSegments(
    new THREE.EdgesGeometry(new THREE.BoxGeometry(setW + 0.16, setH + 0.16, 0.11)),
    new THREE.LineBasicMaterial({ color: 0x9cc4ff, transparent: true, opacity: 0.35 })
  );
  setRim.position.z = -0.07;
  settingsGroup.add(setRim);
  const setMat = new THREE.MeshBasicMaterial({ map: settingsTex, transparent: true, opacity: 1 });
  const setMesh = new THREE.Mesh(new THREE.PlaneGeometry(setW, setH), setMat);
  settingsGroup.add(setMesh);

  // ---- 7. 2D Architectural HUD & Kinetic Typography Overlay (1920x1080) ----
  const hudCanvas = document.getElementById("hud");
  hudCanvas.width = WIDTH;
  hudCanvas.height = HEIGHT;
  const hctx = hudCanvas.getContext("2d");

  function drawHud(t) {
    hctx.clearRect(0, 0, WIDTH, HEIGHT);

    // Subtle film vignette around edges
    const vig = hctx.createRadialGradient(
      WIDTH / 2,
      HEIGHT / 2,
      WIDTH * 0.28,
      WIDTH / 2,
      HEIGHT / 2,
      WIDTH * 0.68
    );
    vig.addColorStop(0, "rgba(6, 7, 11, 0)");
    vig.addColorStop(1, "rgba(4, 5, 8, 0.42)");
    hctx.fillStyle = vig;
    hctx.fillRect(0, 0, WIDTH, HEIGHT);

    // ---- ACT 1: Brand Hook & Viewfinder Reveal (0.0s .. 3.4s) ----
    if (t < 3.45) {
      const outA = 1 - smoothstep(2.75, 3.25, t);
      if (outA > 0.005) {
        hctx.save();
        hctx.globalAlpha = outA;
        // Dark studio backdrop for crisp intro
        hctx.fillStyle = `rgba(6, 7, 11, ${0.92 * outA})`;
        hctx.fillRect(0, 0, WIDTH, HEIGHT);

        // Subtle radial Stormlight bloom behind title
        const bloom = hctx.createRadialGradient(WIDTH / 2, HEIGHT / 2 - 20, 20, WIDTH / 2, HEIGHT / 2 - 20, 560);
        bloom.addColorStop(0, "rgba(156, 196, 255, 0.13)");
        bloom.addColorStop(1, "rgba(156, 196, 255, 0)");
        hctx.fillStyle = bloom;
        hctx.fillRect(0, 0, WIDTH, HEIGHT);

        // 4 architectural viewfinder brackets snapping inward!
        const snap = easeOutQuint(t / 0.85);
        const boxW = lerp(1180, 620, snap);
        const boxH = lerp(620, 320, snap);
        const bx = (WIDTH - boxW) / 2;
        const by = (HEIGHT - boxH) / 2 - 24;
        const arm = 34;

        hctx.strokeStyle = "rgba(156, 196, 255, 0.78)";
        hctx.lineWidth = 2.5;
        hctx.beginPath();
        // TL
        hctx.moveTo(bx, by + arm);
        hctx.lineTo(bx, by);
        hctx.lineTo(bx + arm, by);
        // TR
        hctx.moveTo(bx + boxW - arm, by);
        hctx.lineTo(bx + boxW, by);
        hctx.lineTo(bx + boxW, by + arm);
        // BL
        hctx.moveTo(bx, by + boxH - arm);
        hctx.lineTo(bx, by + boxH);
        hctx.lineTo(bx + arm, by + boxH);
        // BR
        hctx.moveTo(bx + boxW - arm, by + boxH);
        hctx.lineTo(bx + boxW, by + boxH);
        hctx.lineTo(bx + boxW, by + boxH - arm);
        hctx.stroke();

        // Top mono eyebrow
        const eyeP = easeOutCubic((t - 0.2) / 0.55);
        hctx.save();
        hctx.globalAlpha = outA * eyeP;
        hctx.font = "500 18px 'IBM Plex Mono', monospace";
        hctx.textAlign = "center";
        hctx.textBaseline = "middle";
        hctx.fillStyle = PALETTE.stormlight;
        hctx.fillText("RUST + RUNE   ·   NATIVE WAYLAND / HYPRLAND", WIDTH / 2, HEIGHT / 2 - 122 + (1 - eyeP) * 16);
        hctx.restore();

        // Main Brand Mark + "Veil" Display Title
        const titleP = easeOutQuint((t - 0.32) / 0.65);
        hctx.save();
        hctx.globalAlpha = outA * titleP;
        const ty = HEIGHT / 2 - 34 + (1 - titleP) * 28;
        drawVeilMark(hctx, WIDTH / 2 - 156, ty - 34, 66);
        hctx.font = "600 112px 'IBM Plex Sans', sans-serif";
        hctx.textAlign = "left";
        hctx.textBaseline = "middle";
        hctx.fillStyle = "#f5f7fb";
        hctx.fillText("Veil", WIDTH / 2 - 64, ty);
        hctx.restore();

        // Subtitle
        const subP = easeOutCubic((t - 0.65) / 0.55);
        hctx.save();
        hctx.globalAlpha = outA * subP;
        hctx.font = "400 28px 'IBM Plex Sans', sans-serif";
        hctx.textAlign = "center";
        hctx.textBaseline = "middle";
        hctx.fillStyle = "#aeb6c8";
        hctx.fillText(
          "Freeze-first native screenshot & in-place annotation.",
          WIDTH / 2,
          HEIGHT / 2 + 56 + (1 - subP) * 16
        );
        hctx.restore();

        // Bottom subtle keycap strip
        const capP = easeOutCubic((t - 1.15) / 0.55);
        if (capP > 0.01) {
          hctx.save();
          hctx.globalAlpha = outA * capP * 0.92;
          const items = [
            ["Freeze", "0 ms"],
            ["1–9", "Annotate"],
            ["K", "Clean Frame"],
            ["^P", "Float Pin"],
            ["0 MB", "Idle VRAM"],
          ];
          const itemW = 198;
          const totalW = items.length * itemW - 14;
          let ix = (WIDTH - totalW) / 2;
          const iy = HEIGHT / 2 + 190 + (1 - capP) * 14;
          for (const [k, v] of items) {
            roundRectPath(hctx, ix, iy, itemW - 14, 40, 6);
            hctx.fillStyle = "rgba(18, 21, 28, 0.85)";
            hctx.fill();
            hctx.strokeStyle = "rgba(156, 196, 255, 0.2)";
            hctx.lineWidth = 1;
            hctx.stroke();

            hctx.font = "500 14px 'IBM Plex Mono', monospace";
            hctx.textBaseline = "middle";
            hctx.textAlign = "left";
            hctx.fillStyle = PALETTE.stormlight;
            hctx.fillText(k, ix + 14, iy + 20.5);
            hctx.font = "400 14px 'IBM Plex Sans', sans-serif";
            hctx.fillStyle = "#c8d0df";
            hctx.textAlign = "right";
            hctx.fillText(v, ix + itemW - 28, iy + 20.5);
            ix += itemW;
          }
          hctx.restore();
        }
        hctx.restore();
      }
    }

    // Freeze shutter flash across whole frame at t = 2.86s
    if (t >= 2.84 && t < 3.22) {
      const f = Math.sin(((t - 2.84) / 0.38) * Math.PI);
      hctx.fillStyle = `rgba(156, 196, 255, ${f * 0.22})`;
      hctx.fillRect(0, 0, WIDTH, HEIGHT);
    }

    // ---- ACTS 2–5: Editorial Top-Left Chapter Callout + Top-Right Status Badge ----
    if (t >= 3.2 && t < 23.15) {
      const chapters = [
        {
          start: 3.3,
          end: 8.15,
          num: "01",
          title: "FREEZE & SNAP",
          sub: "Instant Wayland freeze  ·  Hyprland window snap  ·  11×11 pixel loupe",
        },
        {
          start: 8.15,
          end: 15.15,
          num: "02",
          title: "ANNOTATE IN PLACE",
          sub: "9 vector tools  ·  1:1 GPU/CPU parity  ·  Destructive pixelate redact",
        },
        {
          start: 15.15,
          end: 19.05,
          num: "03",
          title: "CLEAN FRAME & COPY",
          sub: "One keystroke [K]  ·  Architectural card wrapper  ·  Instant clipboard",
        },
        {
          start: 19.05,
          end: 23.05,
          num: "04",
          title: "FLOATING PINS",
          sub: "Always-on-top  ·  Wheel zoom  ·  Rotate  ·  Native Wayland ghost click-through",
        },
      ];

      for (const ch of chapters) {
        if (t >= ch.start - 0.15 && t <= ch.end + 0.25) {
          const inP = easeOutCubic((t - ch.start) / 0.42);
          const outP = 1 - smoothstep(ch.end - 0.25, ch.end + 0.15, t);
          const a = clamp01(inP) * clamp01(outP);
          if (a > 0.01) {
            hctx.save();
            hctx.globalAlpha = a;
            const bx = 56;
            const by = 36 + (1 - inP) * 12;

            // Measure card width for frosted obsidian backdrop pill
            hctx.font = "600 15px 'IBM Plex Mono', monospace";
            const numW = hctx.measureText(ch.num).width;
            hctx.font = "400 14.5px 'IBM Plex Mono', monospace";
            const subW = hctx.measureText(ch.sub).width;
            const cardW = Math.max(subW + 32, 360);
            const cardH = 74;

            roundRectPath(hctx, bx - 14, by - 10, cardW, cardH, 8);
            hctx.fillStyle = "rgba(8, 10, 15, 0.84)";
            hctx.fill();
            hctx.strokeStyle = "rgba(255, 255, 255, 0.1)";
            hctx.lineWidth = 1;
            hctx.stroke();

            // Pill tag `01 / FREEZE & SNAP`
            hctx.font = "600 15px 'IBM Plex Mono', monospace";
            roundRectPath(hctx, bx, by, numW + 20, 26, 4);
            hctx.fillStyle = "rgba(156, 196, 255, 0.16)";
            hctx.fill();
            hctx.strokeStyle = "rgba(156, 196, 255, 0.45)";
            hctx.lineWidth = 1;
            hctx.stroke();

            hctx.textBaseline = "middle";
            hctx.textAlign = "left";
            hctx.fillStyle = PALETTE.stormlight;
            hctx.fillText(ch.num, bx + 10, by + 13.5);

            hctx.font = "600 21px 'IBM Plex Sans', sans-serif";
            hctx.fillStyle = "#f4f6fa";
            hctx.fillText(ch.title, bx + numW + 32, by + 13.5);

            hctx.font = "400 14.5px 'IBM Plex Mono', monospace";
            hctx.fillStyle = "#9aa4b8";
            hctx.fillText(ch.sub, bx, by + 44);
            hctx.restore();
          }
        }
      }

      // Top-right persistent Veil brand + live telemetry badge
      const badgeA = smoothstep(3.3, 3.7, t) * (1 - smoothstep(22.7, 23.05, t));
      if (badgeA > 0.01) {
        hctx.save();
        hctx.globalAlpha = badgeA;
        const isPinAct = t >= 19.1;
        const pillText = isPinAct
          ? "MULTI-REGION  ·  SCROLL STITCH  ·  MP4 / GIF"
          : "VEIL  ·  RUNE GPU  ·  0 MB IDLE VRAM";
        hctx.font = "500 13px 'IBM Plex Mono', monospace";
        const tw = hctx.measureText(pillText).width;
        const pw = tw + 46;
        const px = WIDTH - 64 - pw;
        const py = 46;

        roundRectPath(hctx, px, py, pw, 32, 6);
        hctx.fillStyle = "rgba(14, 17, 24, 0.85)";
        hctx.fill();
        hctx.strokeStyle = "rgba(255, 255, 255, 0.12)";
        hctx.lineWidth = 1;
        hctx.stroke();

        // Subtle live indicator dot
        hctx.beginPath();
        hctx.arc(px + 18, py + 16, 4, 0, Math.PI * 2);
        hctx.fillStyle = isPinAct ? PALETTE.verdigris : PALETTE.stormlight;
        hctx.fill();

        hctx.fillStyle = "#cdd5e3";
        hctx.textBaseline = "middle";
        hctx.fillText(pillText, px + 32, py + 16.5);
        hctx.restore();
      }
    }

    // ---- ACT 4: Exact Veil Post-Capture Toast Sliding In Bottom-Right (17.1s .. 19.15s) ----
    if (t >= 17.05 && t <= 19.25) {
      const tIn = easeOutBack((t - 17.1) / 0.42);
      const tOut = 1 - smoothstep(18.75, 19.15, t);
      const a = clamp01((t - 17.1) / 0.2) * tOut;
      if (a > 0.01) {
        const tw = 516;
        const th = 104;
        const tx = WIDTH - 64 - tw + (1 - Math.min(1.06, tIn)) * 90;
        const ty = HEIGHT - 64 - th;
        drawVeilToast(hctx, cleanFrameCanvas, tx, ty, tw, th, a);
      }
    }

    // ---- ACT 5: Clear Floating Pin Caption Pills (19.6s .. 22.8s) ----
    if (t >= 19.55 && t <= 22.95) {
      const capIn = easeOutCubic((t - 19.6) / 0.45);
      const capOut = 1 - smoothstep(22.5, 22.9, t);
      const ca = clamp01(capIn) * capOut;
      if (ca > 0.01) {
        const ghostActive = t >= 21.3;
        const leftLabel = "ALWAYS-ON-TOP PIN  ·  SCROLL ZOOM 125%";
        const rightLabel = ghostActive
          ? "GHOST CLICK-THROUGH [Ctrl+T]  ·  45% OPACITY · PASSES CLICKS"
          : "FLOATING REFERENCE PIN  ·  [Ctrl+T] FOR GHOST MODE";

        drawPinCaption(hctx, 136, 948 + (1 - capIn) * 14, leftLabel, false, ca);
        drawPinCaption(hctx, 1024, 948 + (1 - capIn) * 14, rightLabel, ghostActive, ca);
      }
    }

    // ---- ACT 6: Zero-Bloat Architecture Spec Bento (23.0s .. 25.65s) ----
    if (t >= 22.95 && t <= 25.75) {
      const fadeOut = 1 - smoothstep(25.2, 25.65, t);
      const headP = easeOutCubic((t - 23.05) / 0.45);
      hctx.save();
      hctx.globalAlpha = clamp01(headP) * fadeOut;
      hctx.font = "500 16px 'IBM Plex Mono', monospace";
      hctx.fillStyle = PALETTE.stormlight;
      hctx.textBaseline = "middle";
      hctx.fillText("ARCHITECTURE  ·  BUILT FOR ZERO BLOAT", 96, 152 + (1 - headP) * 16);

      hctx.font = "600 54px 'IBM Plex Sans', sans-serif";
      hctx.fillStyle = "#f4f6fa";
      hctx.fillText("Native speed.", 96, 214 + (1 - headP) * 18);
      hctx.fillStyle = "#8c96ab";
      hctx.fillText("Zero idle footprint.", 96, 274 + (1 - headP) * 18);
      hctx.restore();

      const specs = [
        {
          delay: 23.22,
          metric: "0.0 MB",
          label: "Idle GPU VRAM",
          detail: "release_gpu_when_hidden()",
          accent: PALETTE.stormlight,
        },
        {
          delay: 23.42,
          metric: "Rust + Rune",
          label: "Native GPU UI",
          detail: "Zero Electron · Zero SQLite bloat",
          accent: PALETTE.verdigris,
        },
        {
          delay: 23.62,
          metric: "1:1 Parity",
          label: "GPU Preview = CPU Export",
          detail: "tiny-skia vectors · HDR 10-bit",
          accent: PALETTE.amber,
        },
        {
          delay: 23.82,
          metric: "All-in-One",
          label: "Complete Capture Suite",
          detail: "Multi-Region · Scroll · MP4/GIF · OCR · QR",
          accent: PALETTE.garnet,
        },
      ];

      specs.forEach((sp, i) => {
        const col = i % 2;
        const row = Math.floor(i / 2);
        const p = easeOutQuint((t - sp.delay) / 0.5);
        const a = clamp01((t - sp.delay) / 0.25) * fadeOut;
        if (a <= 0.01) return;

        const cw = 436;
        const ch = 176;
        const cx = 96 + col * (cw + 22);
        const cy = 356 + row * (ch + 22) + (1 - p) * 24;

        hctx.save();
        hctx.globalAlpha = a;
        roundRectPath(hctx, cx, cy, cw, ch, 10);
        hctx.fillStyle = "rgba(16, 20, 28, 0.88)";
        hctx.fill();
        hctx.strokeStyle = "rgba(255, 255, 255, 0.11)";
        hctx.lineWidth = 1.2;
        hctx.stroke();

        // Top accent hairline
        hctx.fillStyle = sp.accent;
        hctx.fillRect(cx + 22, cy, 46, 2.5);

        hctx.font = "600 40px 'IBM Plex Sans', sans-serif";
        hctx.fillStyle = sp.accent;
        hctx.textBaseline = "middle";
        hctx.fillText(sp.metric, cx + 22, cy + 56);

        hctx.font = "500 18px 'IBM Plex Sans', sans-serif";
        hctx.fillStyle = "#edf1f8";
        hctx.fillText(sp.label, cx + 22, cy + 104);

        hctx.font = "400 13.5px 'IBM Plex Mono', monospace";
        hctx.fillStyle = "#8791a6";
        hctx.fillText(sp.detail, cx + 22, cy + 138);
        hctx.restore();
      });
    }

    // ---- ACT 7: Iconic Outro Hero Lockup (25.55s .. 28.0s) ----
    if (t >= 25.5) {
      const p = easeOutQuint((t - 25.55) / 0.85);
      const a = clamp01((t - 25.55) / 0.35);

      hctx.save();
      hctx.globalAlpha = a;
      hctx.fillStyle = `rgba(6, 7, 11, ${0.86 * a})`;
      hctx.fillRect(0, 0, WIDTH, HEIGHT);

      // Center Stormlight bloom
      const bloom = hctx.createRadialGradient(WIDTH / 2, HEIGHT / 2 - 20, 10, WIDTH / 2, HEIGHT / 2 - 20, 520);
      bloom.addColorStop(0, "rgba(156, 196, 255, 0.14)");
      bloom.addColorStop(1, "rgba(156, 196, 255, 0)");
      hctx.fillStyle = bloom;
      hctx.fillRect(0, 0, WIDTH, HEIGHT);

      // Viewfinder brackets lock cleanly around hero lockup
      const bw = lerp(920, 680, p);
      const bh = lerp(460, 340, p);
      const bx = (WIDTH - bw) / 2;
      const by = (HEIGHT - bh) / 2 - 14;
      const arm = 30;
      hctx.strokeStyle = "rgba(156, 196, 255, 0.72)";
      hctx.lineWidth = 2.2;
      hctx.beginPath();
      hctx.moveTo(bx, by + arm);
      hctx.lineTo(bx, by);
      hctx.lineTo(bx + arm, by);
      hctx.moveTo(bx + bw - arm, by);
      hctx.lineTo(bx + bw, by);
      hctx.lineTo(bx + bw, by + arm);
      hctx.moveTo(bx, by + bh - arm);
      hctx.lineTo(bx, by + bh);
      hctx.lineTo(bx + arm, by + bh);
      hctx.moveTo(bx + bw - arm, by + bh);
      hctx.lineTo(bx + bw, by + bh);
      hctx.lineTo(bx + bw, by + bh - arm);
      hctx.stroke();

      // Mark + Veil Title
      const ty = HEIGHT / 2 - 64 + (1 - p) * 20;
      drawVeilMark(hctx, WIDTH / 2 - 150, ty - 33, 64);
      hctx.font = "600 106px 'IBM Plex Sans', sans-serif";
      hctx.textAlign = "left";
      hctx.textBaseline = "middle";
      hctx.fillStyle = "#f5f7fb";
      hctx.fillText("Veil", WIDTH / 2 - 62, ty);

      // Tagline
      hctx.textAlign = "center";
      hctx.font = "400 28px 'IBM Plex Sans', sans-serif";
      hctx.fillStyle = "#b5bed0";
      hctx.fillText("Freeze-first native screenshots for Linux.", WIDTH / 2, HEIGHT / 2 + 24 + (1 - p) * 16);

      // Repo & stack mono pill
      const pillTxt = "github.com/grok-insider/veil   ·   MIT   ·   Rust + Rune";
      hctx.font = "500 18px 'IBM Plex Mono', monospace";
      const pw = hctx.measureText(pillTxt).width + 52;
      const px = (WIDTH - pw) / 2;
      const py = HEIGHT / 2 + 86 + (1 - p) * 14;
      roundRectPath(hctx, px, py, pw, 46, 8);
      hctx.fillStyle = "rgba(18, 22, 31, 0.94)";
      hctx.fill();
      hctx.strokeStyle = "rgba(156, 196, 255, 0.45)";
      hctx.lineWidth = 1.4;
      hctx.stroke();

      hctx.fillStyle = PALETTE.stormlight;
      hctx.fillText(pillTxt, WIDTH / 2, py + 23.5);
      hctx.restore();
    }

    // Subtle 2.5px timeline progress hairline along bottom edge
    const prog = clamp01(t / 28.0);
    hctx.fillStyle = "rgba(255,255,255,0.06)";
    hctx.fillRect(0, HEIGHT - 3, WIDTH, 3);
    hctx.fillStyle = "rgba(156, 196, 255, 0.72)";
    hctx.fillRect(0, HEIGHT - 3, WIDTH * prog, 3);
  }

  // ---- 8. Deterministic Frame Renderer ----
  function renderFrame(frameIdx) {
    const t = frameIdx / FPS;

    // Gentle ambient 3D particle drift
    motes.rotation.y = t * 0.035;
    motes.rotation.x = Math.sin(t * 0.2) * 0.04;

    // Update live desktop CanvasTexture when desktop is visible (2.4s .. 23.2s)
    if (t >= 2.4 && t <= 23.2) {
      renderVeilDesktop(liveDesktopCanvas, baseDesktopCanvas, t);
      desktopTex.needsUpdate = true;
    }

    // ---- Camera & 3D Scene Choreography per Act ----
    let camX = 0,
      camY = 0.25,
      camZ = 18.2;
    let lookX = 0,
      lookY = -0.15,
      lookZ = 0;

    let deskPosY = -0.35;
    let deskPosZ = 0;
    let deskRotY = 0;
    let deskRotX = 0;
    let deskVisible = true;
    let deskOpacity = 1;

    // Act 1 -> Act 2 swoop in (2.5s .. 3.8s)
    if (t < 3.8) {
      const p = easeOutQuint((t - 2.65) / 1.15);
      camZ = lerp(24.5, 16.4, p);
      camY = lerp(2.2, 0.55, p);
      camX = lerp(-2.4, -0.7, p);
      deskRotY = lerp(-0.22, 0.09, p);
      deskRotX = lerp(0.14, 0.035, p);
      deskPosY = lerp(-1.4, -0.42, p);
      deskOpacity = smoothstep(2.6, 3.05, t);
    }
    // Act 2: Window snap + loupe slight push-in, then pull back for drag (3.8s .. 8.2s)
    else if (t < 8.2) {
      const zoomIn = smoothstep(3.8, 4.9, t) * (1 - smoothstep(5.3, 6.4, t));
      const dragGlide = easeInOutCubic((t - 5.5) / 2.7);
      camX = lerp(-0.7, -1.75, zoomIn) + lerp(0, 0.55, dragGlide);
      camY = lerp(0.55, 0.15, zoomIn) + lerp(0, -0.08, dragGlide);
      camZ = lerp(16.6, 15.1, zoomIn) + lerp(0, 0.3, dragGlide);
      lookX = lerp(0, -1.3, zoomIn);
      lookY = lerp(-0.25, -0.45, zoomIn);
      deskRotY = lerp(0.09, 0.03, dragGlide);
      deskRotX = lerp(0.035, 0.02, dragGlide);
      deskPosY = lerp(-0.48, -0.68, zoomIn);
    }
    // Act 3: In-place annotations subtle sweeping cinema dolly (8.2s .. 15.2s)
    else if (t < 15.2) {
      const p = easeInOutCubic((t - 8.2) / 7.0);
      camX = lerp(-0.15, 0.95, p);
      camY = lerp(0.47, 0.25, p);
      camZ = lerp(16.0, 15.1, Math.sin(p * Math.PI));
      lookX = lerp(-0.1, 0.35, p);
      lookY = -0.35;
      deskRotY = lerp(0.03, -0.06, p);
      deskRotX = 0.025;
      deskPosY = -0.42;
    }
    // Act 4: Clean Frame 3D lift & specular glint (15.2s .. 19.1s)
    else if (t < 19.1) {
      const p = easeOutQuint((t - 15.65) / 1.45);
      camX = lerp(0.95, 0.0, p);
      camY = lerp(0.25, 0.35, p);
      camZ = lerp(15.6, 16.2, p);
      lookX = lerp(0.35, 0.0, p);
      lookY = -0.25;
      deskRotY = lerp(-0.06, -0.04, p);
      deskRotX = lerp(0.025, 0.05, p);
      deskPosZ = lerp(0, -2.6, p);
      deskPosY = lerp(-0.42, -0.55, p);
      deskOpacity = lerp(1, 0.32, smoothstep(15.85, 16.9, t));
    }
    // Act 5: Floating Pins 3D Z-depth orbit (19.1s .. 23.0s)
    else if (t < 23.0) {
      const enter = easeOutQuint((t - 19.1) / 1.15);
      const orbit = (t - 19.1) / 3.9;
      camX = lerp(0.0, 2.6, enter) + Math.sin(orbit * Math.PI) * 0.9;
      camY = lerp(0.35, 1.05, enter);
      camZ = lerp(16.2, 16.6, enter);
      lookX = 0.15;
      lookY = -0.25;
      deskRotY = lerp(-0.04, -0.18, enter);
      deskRotX = lerp(0.05, 0.07, enter);
      deskPosZ = lerp(-2.6, -2.2, enter);
      deskPosY = -0.55;
      deskOpacity = lerp(0.32, 0.72, enter) * (1 - smoothstep(22.5, 23.0, t));
    }
    // Act 6 & 7: Architecture bento + Outro resolve (23.0s .. 28.0s)
    else {
      deskVisible = false;
      camX = 0;
      camY = 0.15;
      camZ = 16.8;
      lookX = 0;
      lookY = 0;
    }

    camera.position.set(camX, camY, camZ);
    camera.lookAt(lookX, lookY, lookZ);

    desktopGroup.visible = deskVisible && deskOpacity > 0.01;
    desktopGroup.position.set(0, deskPosY, deskPosZ);
    desktopGroup.rotation.set(deskRotX, deskRotY, 0);
    screenMat.opacity = deskOpacity;
    chassisMat.transparent = deskOpacity < 0.99;
    chassisMat.opacity = deskOpacity;
    rimLine.material.opacity = 0.24 * deskOpacity;

    // ---- Clean Frame 3D Card Animation (15.65s .. 19.35s) ----
    if (t >= 15.65 && t <= 19.35) {
      const lift = easeOutQuint((t - 15.65) / 1.15);
      const exit = smoothstep(18.8, 19.3, t);
      cleanFrameGroup.visible = true;
      cleanFrameGroup.position.set(
        lerp(0.4, -0.25, lift),
        lerp(-0.25, -0.22, lift) + exit * 1.4,
        lerp(0.12, 2.65, lift) - exit * 2.2
      );
      cleanFrameGroup.rotation.set(
        lerp(0.02, 0.04, lift),
        lerp(-0.05, 0.1, easeInOutCubic((t - 15.65) / 3.4)),
        0
      );
      const sc = lerp(0.86, 1.02, lift);
      cleanFrameGroup.scale.set(sc, sc, 1);
      cleanFrameMat.uniforms.uOpacity.value = clamp01(lift * 2.4) * (1 - exit);
      cleanFrameMat.uniforms.uSweep.value = lerp(-0.45, 1.55, smoothstep(16.1, 18.2, t));
      cfShadowMat.opacity = 0.62 * clamp01(lift) * (1 - exit);
    } else {
      cleanFrameGroup.visible = false;
    }

    // ---- Floating Pins 3D Animation (19.1s .. 23.1s) ----
    if (t >= 19.1 && t <= 23.1) {
      const pIn = easeOutQuint((t - 19.1) / 0.95);
      const pOut = smoothstep(22.55, 23.05, t);
      const zoomP = easeInOutCubic((t - 20.1) / 0.9);
      const ghostP = smoothstep(21.25, 21.75, t);
      const floatBob = Math.sin((t - 19.1) * 2.4) * 0.08;

      pinsGroup.visible = true;

      // Pin 1 (Hero annotated pin floating forward in Z-space on the left)
      const s1 = lerp(0.92, 1.06, zoomP) * lerp(0.86, 1.0, pIn);
      pin1Wrap.position.set(
        lerp(-3.8, -3.15, pIn),
        lerp(-0.9, -0.28, pIn) + floatBob - pOut * 1.2,
        lerp(-0.4, 2.25, pIn)
      );
      pin1Wrap.rotation.set(0.04, lerp(0.16, 0.07, (t - 19.1) / 3.9), 0);
      pin1Wrap.scale.set(s1, s1, 1);
      pin1Mat.opacity = clamp01(pIn * 2) * (1 - pOut);
      pin1Shadow.material.opacity = 0.58 * pin1Mat.opacity;

      // Pin 2 (Secondary pin cleanly to the right demonstrating Ghost Click-Through mode!)
      const p2In = easeOutQuint((t - 19.45) / 0.9);
      pin2Wrap.position.set(
        lerp(4.9, 3.85, p2In),
        lerp(-1.4, -0.58, p2In) - floatBob * 0.7 - pOut * 1.1,
        lerp(-0.6, 1.45, p2In)
      );
      pin2Wrap.rotation.set(0.04, lerp(-0.14, -0.2, (t - 19.1) / 3.9), 0);
      const s2 = lerp(0.86, 1.02, p2In);
      pin2Wrap.scale.set(s2, s2, 1);
      pin2Mat.opacity = clamp01(p2In * 2) * lerp(0.96, 0.56, ghostP) * (1 - pOut);
      pin2Shadow.material.opacity = 0.34 * pin2Mat.opacity;
    } else {
      pinsGroup.visible = false;
    }

    // ---- Real Veil Settings 3D Panel (Act 6: 23.0s .. 25.65s) ----
    if (t >= 23.0 && t <= 25.7) {
      const sIn = easeOutQuint((t - 23.05) / 0.85);
      const sOut = smoothstep(25.2, 25.65, t);
      settingsGroup.visible = true;
      settingsGroup.position.set(
        lerp(5.8, 3.85, sIn),
        lerp(-0.8, -0.1, sIn),
        lerp(-1.5, 0.9, sIn)
      );
      settingsGroup.rotation.set(0.03, lerp(-0.34, -0.18, (t - 23.0) / 2.6), 0);
      const a = clamp01(sIn * 2) * (1 - sOut);
      setMat.opacity = a;
      setFrame.material.transparent = a < 0.99;
      setFrame.material.opacity = a;
      setRim.material.opacity = 0.35 * a;
    } else {
      settingsGroup.visible = false;
    }

    // Render 3D WebGL scene + 2D architectural HUD
    renderer.render(scene, camera);
    drawHud(t);
  }

  window.TOTAL_FRAMES = TOTAL_FRAMES;
  window.FPS = FPS;
  window.renderFrame = renderFrame;
  renderFrame(0);
  window.__ready = true;
}

function drawPinCaption(ctx, x, y, text, highlight, alpha) {
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.font = "500 13.5px 'IBM Plex Mono', monospace";
  const tw = ctx.measureText(text).width;
  const w = tw + 36;
  const h = 36;
  roundRectPath(ctx, x, y, w, h, 6);
  ctx.fillStyle = "rgba(10, 13, 19, 0.9)";
  ctx.fill();
  ctx.strokeStyle = highlight ? "rgba(156, 196, 255, 0.65)" : "rgba(255, 255, 255, 0.14)";
  ctx.lineWidth = 1.2;
  ctx.stroke();

  ctx.beginPath();
  ctx.arc(x + 15, y + h / 2, 4, 0, Math.PI * 2);
  ctx.fillStyle = highlight ? PALETTE.stormlight : PALETTE.verdigris;
  ctx.fill();

  ctx.textBaseline = "middle";
  ctx.textAlign = "left";
  ctx.fillStyle = highlight ? PALETTE.stormlight : "#e2e7f2";
  ctx.fillText(text, x + 28, y + h / 2 + 0.5);
  ctx.restore();
}

boot().catch((err) => {
  console.error(err);
  window.__bootError = String(err);
});
