// Two animated diagrams: how light from the file reaches the display, and how 24 film
// frames fall onto a display's refreshes. Both run only while on screen, and hold still
// for reduced motion.

type Frame = (ctx: CanvasRenderingContext2D, w: number, h: number, now: number) => void;

/** A canvas that redraws every frame while it is visible, or once per change when motion is reduced. */
function stage(canvas: HTMLCanvasElement, reduced: MediaQueryList, frame: Frame, watch: Element = canvas) {
  const ctx = canvas.getContext("2d")!;
  let visible = false,
    id = 0;
  function draw(now: number) {
    id = 0;
    const w = canvas.clientWidth,
      h = canvas.clientHeight;
    if (!w || !h) return;
    const ratio = Math.min(2, devicePixelRatio);
    if (canvas.width !== Math.round(w * ratio) || canvas.height !== Math.round(h * ratio)) {
      canvas.width = Math.round(w * ratio);
      canvas.height = Math.round(h * ratio);
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, w, h);
    frame(ctx, w, h, reduced.matches ? 0 : now);
    if (visible && !document.hidden && !reduced.matches) id = requestAnimationFrame(draw);
  }
  function kick() {
    if (!id && visible && !document.hidden) id = requestAnimationFrame(draw);
  }
  new IntersectionObserver(([e]) => {
    visible = e.isIntersecting;
    kick();
  }).observe(watch);
  new ResizeObserver(kick).observe(watch);
  document.addEventListener("visibilitychange", kick);
  reduced.addEventListener("change", kick);
  return kick;
}

const ease = (t: number) => 1 - (1 - Math.min(1, Math.max(0, t))) ** 3;
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

// ---------------------------------------------------------------------------------------------
// Light from file to display. Each beam is a sample of the film's own pixels at its brightness
// in the file; BitSpring bends it to the brightness the display can show.

const LOG_MIN = -1; // 0.1 cd/m²
const LOG_MAX = 4; // 10,000 cd/m²

/** Highlight roll-off in decades: unchanged below the knee, approaching the peak above it. */
function rolloff(x: number, peak: number) {
  const knee = peak - 0.6;
  if (x <= knee) return x;
  return knee + (peak - knee) * (1 - Math.exp(-(x - knee) / (peak - knee)));
}

type Mode = { fileTop: number; peak: number; map: boolean };
// HDR on: 4,000 to 1,300 cd/m². HDR off: 4,000 to SDR's 100. SDR movie: 100, untouched.
const MODES: Mode[] = [
  { fileTop: Math.log10(4000), peak: Math.log10(1300), map: true },
  { fileTop: Math.log10(4000), peak: 2, map: true },
  { fileTop: 2, peak: 2, map: false },
];

export function signal(reduced: MediaQueryList) {
  const section = document.querySelector<HTMLElement>("#picture")!;
  const canvas = section.querySelector<HTMLCanvasElement>(".light-path")!;
  const unit = canvas.dataset.unit || "cd/m²";
  const number = new Intl.NumberFormat(document.documentElement.lang, { maximumFractionDigits: 1 });
  const samples: { y: number; color: string; phase: number; speed: number }[] = [];
  let from = MODES[0],
    to = MODES[0],
    changed = -1e9;

  // The film's own light: pixels of the opening still, sorted by brightness.
  const still = new Image();
  still.src = "/images/frame1-960.webp";
  still.decode().then(() => {
    const c = document.createElement("canvas");
    c.width = 72;
    c.height = 30;
    const x = c.getContext("2d", { willReadFrequently: true })!;
    x.drawImage(still, 0, 0, 72, 30);
    const d = x.getImageData(0, 0, 72, 30).data;
    const px: [number, number, number, number][] = [];
    for (let i = 0; i < d.length; i += 4) {
      const y = (0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2]) / 255;
      px.push([y, d[i], d[i + 1], d[i + 2]]);
    }
    px.sort((a, b) => a[0] - b[0]);
    const n = 96;
    for (let i = 0; i < n; i++) {
      const [y, r, g, b] = px[Math.round((i / (n - 1)) * (px.length - 1))];
      // Lift the colour towards white so dark pixels still read as light on black.
      const m = (v: number) => Math.round(lerp(v, 255, 0.45));
      samples.push({
        y,
        color: `rgb(${m(r)} ${m(g)} ${m(b)})`,
        phase: (i * 0.618) % 1,
        speed: 0.12 + ((i * 0.37) % 1) * 0.1,
      });
    }
    kick();
  });

  function place() {
    const panel = section.querySelector<HTMLElement>("[role=tabpanel]:not([hidden])");
    const path = panel?.querySelector<HTMLElement>(".path");
    if (!path) return null;
    const s = section.getBoundingClientRect();
    const values = Array.from(path.querySelectorAll(".value"), (v) => v.getBoundingClientRect());
    const top = path.getBoundingClientRect().bottom - s.top + 28;
    canvas.style.top = top + "px";
    return values.map((v) => v.left + v.width / 2 - s.left);
  }

  const kick = stage(canvas, reduced, (ctx, w, h, now) => {
    const xs = place();
    if (!xs) return;
    const [xl, xc, xr] = xs;
    const t = reduced.matches ? 1 : ease((now - changed) / 900);
    const fileTop = lerp(from.fileTop, to.fileTop, t);
    const pad = 18;
    const Y = (decades: number) => pad + (1 - (decades - LOG_MIN) / (LOG_MAX - LOG_MIN)) * (h - 2 * pad);
    const out = (x: number, m: Mode) => (m.map ? rolloff(x, m.peak) : x);

    // Scales, a tick per decade, labelled on the file side.
    ctx.font = "500 11px " + getComputedStyle(document.body).fontFamily;
    ctx.textBaseline = "middle";
    for (const x of [xl, xr]) {
      ctx.fillStyle = "rgb(255 255 255 / 0.22)";
      ctx.fillRect(x - 0.5, Y(LOG_MAX), 1, Y(LOG_MIN) - Y(LOG_MAX));
      for (let d = LOG_MIN; d <= LOG_MAX; d++) ctx.fillRect(x - 4, Y(d) - 0.5, 8, 1);
    }
    ctx.fillStyle = "rgb(255 255 255 / 0.42)";
    ctx.textAlign = "right";
    for (let d = LOG_MIN; d <= LOG_MAX; d++) ctx.fillText(number.format(10 ** d), xl - 12, Y(d));
    ctx.textAlign = "left";
    ctx.fillText(unit, xr + 12, Y(LOG_MIN));

    // The file's brightest point and the display's limit.
    const peak = lerp(from.peak, to.peak, t);
    // Labels sit just above their line, to the right of the scale.
    const mark = (x: number, d: number, label: string) => {
      ctx.fillStyle = "#fff";
      ctx.fillRect(x - 8, Y(d) - 1, 16, 2);
      ctx.font = "600 12px " + getComputedStyle(document.body).fontFamily;
      // On a narrow screen the display's label turns back from the edge.
      const fits = x + 14 + ctx.measureText(label).width <= w;
      ctx.textAlign = fits ? "left" : "right";
      ctx.fillText(label, fits ? x + 14 : x - 14, Y(d) - 12);
    };
    mark(xr, peak, number.format(Math.round(10 ** peak / 10) * 10) + " " + unit);

    // Beams: flat at the file's level, bent by the player, flat at the display's level.
    ctx.globalCompositeOperation = "lighter";
    const bend = Math.min(160, (xr - xl) * 0.22);
    for (const s of samples) {
      const level = (m: Mode) => LOG_MIN + 0.05 + s.y * (m.fileTop - LOG_MIN - 0.05);
      const xin = lerp(level(from), level(to), t);
      const xout = lerp(out(level(from), from), out(level(to), to), t);
      const y0 = Y(xin),
        y1 = Y(xout);
      const path = new Path2D();
      path.moveTo(xl, y0);
      path.lineTo(xc - bend, y0);
      path.bezierCurveTo(xc, y0, xc, y1, xc + bend, y1);
      path.lineTo(xr, y1);
      ctx.strokeStyle = s.color;
      ctx.globalAlpha = 0.2;
      ctx.lineWidth = 1;
      ctx.stroke(path);
      // A streak of light travelling along the beam, brightest at its head.
      const at = (u: number) => {
        const x = lerp(xl, xr, u);
        const k = Math.min(1, Math.max(0, (x - (xc - bend)) / (2 * bend)));
        return [x, lerp(y0, y1, k * k * (3 - 2 * k))];
      };
      const u = (s.phase + (now / 1000) * s.speed) % 1;
      ctx.lineCap = "round";
      ctx.lineWidth = 1.6;
      for (let j = 0; j < 8; j++) {
        const [ax, ay] = at(Math.max(0, u - (j + 1) * 0.008));
        const [bx, by] = at(Math.max(0, u - j * 0.008));
        ctx.globalAlpha = 0.85 * (1 - j / 8) ** 2;
        ctx.beginPath();
        ctx.moveTo(ax, ay);
        ctx.lineTo(bx, by);
        ctx.stroke();
      }
    }
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = "source-over";
    mark(xl, fileTop, number.format(Math.round(10 ** fileTop)) + " " + unit);
  }, section); // the canvas moves under the active panel as it draws, so watch the section

  return (index: number) => {
    const now = performance.now();
    // Start from wherever the beams are now, so a quick second click does not jump.
    const t = ease((now - changed) / 900);
    from = {
      fileTop: lerp(from.fileTop, to.fileTop, t),
      peak: lerp(from.peak, to.peak, t),
      map: t < 0.5 ? from.map : to.map,
    };
    to = MODES[index];
    changed = now;
    kick();
  };
}

// ---------------------------------------------------------------------------------------------
// 24 frames a second on a 60 Hz display: 3, 2, 3, 2 refreshes. On 120 Hz: 5 each.
// A slowed-down pan shows the result: uneven steps stutter, even steps glide.

const SLOW = 12; // replay at 1/12 speed so a 42 ms frame lasts half a second
const FRAMES = 6;

export function cadence(reduced: MediaQueryList) {
  const box = document.querySelector<HTMLElement>("#cadence .film-strip")!;
  const canvas = box.querySelector("canvas")!;
  const text = canvas.dataset as { frames: string; refreshes: string; ms: string; slowed: string; hz: string };
  let rate = 120,
    previous = 120,
    changed = -1e9;
  const still = new Image();
  still.src = "/images/frame1-960.webp";
  still.decode().then(() => kick(), () => {});

  const holds = (hz: number) =>
    Array.from({ length: FRAMES }, (_, i) => (hz === 60 ? (i % 2 ? 2 : 3) : hz / 24));

  const kick = stage(canvas, reduced, (ctx, w, h, now) => {
    const face = getComputedStyle(document.body).fontFamily;
    const narrow = w < 640; // the same width as the container query in features.css
    // Preview on the left (or on top), the timeline beside it.
    const pw = narrow ? w : Math.round(w * 0.36);
    const ph = narrow ? Math.round(w / 2.4) : h;
    const tx = narrow ? 0 : pw + 40;
    // The timeline is about 160 px tall: centred beside the preview, or under it.
    const ty = narrow ? ph + 28 : Math.max(0, (h - 160) / 2);
    const tw = w - tx;

    const span = FRAMES / 24; // seconds of film shown
    const loop = span * SLOW * 1000;
    const time = reduced.matches ? span * 0.08 : (((now % loop) + loop) % loop) / (SLOW * 1000);
    const mix = reduced.matches ? 1 : ease((now - changed) / 700);
    const a = holds(previous),
      b = holds(rate);
    // Seconds each frame stays on screen, blended while the rate changes.
    const seconds = a.map((n, i) => lerp(n / previous, b[i] / rate, mix));
    const total = seconds.reduce((s, v) => s + v, 0);
    let shown = 0,
      acc = 0;
    for (let i = 0; i < FRAMES; i++) {
      if (time >= (acc / total) * span) shown = i;
      acc += seconds[i];
    }

    // The preview: the camera pans one step per film frame.
    if (still.complete && still.naturalWidth) {
      // A 1.3× crop leaves room to pan even when the preview has the still's own shape.
      const sh = still.naturalHeight / 1.3,
        sw = (sh * pw) / ph;
      const travel = still.naturalWidth - sw;
      const sx = travel * (0.25 + (0.5 * shown) / (FRAMES - 1));
      ctx.drawImage(still, sx, (still.naturalHeight - sh) / 2, sw, sh, 0, 0, pw, ph);
    }
    ctx.strokeStyle = "rgb(255 255 255 / 0.2)";
    ctx.strokeRect(0.5, 0.5, pw - 1, ph - 1);
    ctx.font = "500 12px " + face;
    ctx.textBaseline = "alphabetic";
    ctx.textAlign = "left";
    ctx.fillStyle = "rgb(0 0 0 / 0.55)";
    const label = text.slowed;
    const lw = ctx.measureText(label).width + 20;
    ctx.fillRect(10, ph - 34, lw, 24);
    ctx.fillStyle = "#fff";
    ctx.fillText(label, 20, ph - 17);

    // Film frames: one block per frame, as wide as the time it stays on screen.
    const rowH = 56;
    const y1 = ty + 26;
    ctx.fillStyle = "rgb(255 255 255 / 0.5)";
    ctx.fillText(text.frames, tx, ty + 14);
    let x = tx;
    const gap = 4;
    const ms = Math.round;
    for (let i = 0; i < FRAMES; i++) {
      const bw = (seconds[i] / total) * tw;
      const on = i === shown;
      ctx.fillStyle = on ? "#fff" : "rgb(255 255 255 / 0.08)";
      ctx.fillRect(x, y1, bw - gap, rowH);
      ctx.fillStyle = on ? "#000" : "rgb(255 255 255 / 0.7)";
      ctx.font = "600 13px " + face;
      ctx.fillText(String(i + 1), x + (bw > 60 ? 10 : 6), y1 + 22);
      ctx.font = "400 12px " + face;
      ctx.fillStyle = on ? "rgb(0 0 0 / 0.6)" : "rgb(255 255 255 / 0.45)";
      const time = ms(seconds[i] * 1000) + " " + text.ms;
      const pad = bw > 60 ? 10 : 6;
      if (ctx.measureText(time).width + 2 * pad <= bw - gap) ctx.fillText(time, x + pad, y1 + rowH - 12);
      x += bw;
    }

    // Display refreshes: a tick each, evenly spaced, the current one bright.
    const y2 = y1 + rowH + 40;
    ctx.fillStyle = "rgb(255 255 255 / 0.5)";
    ctx.font = "500 12px " + face;
    ctx.fillText(`${text.refreshes}, ${rate} ${text.hz}`, tx, y2 - 12);
    const ticks = Math.round(span * rate);
    const current = Math.floor((time / span) * ticks);
    for (let i = 0; i < ticks; i++) {
      const px = tx + ((i + 0.5) / ticks) * tw;
      ctx.fillStyle = i === current ? "#fff" : "rgb(255 255 255 / 0.35)";
      const tall = i === current ? 26 : 16;
      ctx.fillRect(px - 1, y2, 2, tall);
    }

    // The playhead runs at constant speed across both rows.
    if (!reduced.matches) {
      const px = tx + (time / span) * tw;
      ctx.fillStyle = "rgb(255 255 255 / 0.85)";
      ctx.fillRect(px - 0.5, y1 - 8, 1, y2 + 34 - y1);
    }
  });

  return (hz: number) => {
    previous = rate;
    rate = hz;
    changed = performance.now();
    kick();
  };
}
