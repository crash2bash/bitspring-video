// Feature illustrations are drawn on demand. The animated ones (demos.ts, audio-gl.ts) run
// only while on screen.
import { nightLight, speechLight } from "./audio-gl";
import { films } from "./films";
import { cadence, signal } from "./demos";

type Paint = (ctx: CanvasRenderingContext2D, w: number, h: number, value: number) => void;
const tau = Math.PI * 2;
// Drawn in white light only: colour on this page belongs to the film.
const white = "#ffffff",
  grey = "#8a8a8a";

function illustration(selector: string, paint: Paint, reduced: MediaQueryList) {
  const canvas = document.querySelector<HTMLCanvasElement>(selector)!;
  const ctx = canvas.getContext("2d")!;
  let visible = false,
    current = 1,
    goal = 1,
    start = 0,
    id = 0;
  function draw() {
    const w = canvas.clientWidth,
      h = canvas.clientHeight;
    if (!w || !h || !visible || document.hidden) return;
    const ratio = Math.min(1.6, window.devicePixelRatio, 2400 / w);
    if (canvas.width !== Math.round(w * ratio) || canvas.height !== Math.round(h * ratio)) {
      canvas.width = Math.round(w * ratio);
      canvas.height = Math.round(h * ratio);
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, w, h);
    ctx.save();
    paint(ctx, w, h, current);
    ctx.restore();
  }
  function set(to: number, animate = true) {
    const from = current;
    goal = to;
    cancelAnimationFrame(id);
    if (!animate || !visible || reduced.matches || document.hidden) {
      current = to;
      draw();
      return;
    }
    start = performance.now();
    function frame(now: number) {
      const t = reduced.matches || !visible || document.hidden ? 1 : Math.min(1, Math.max(0, (now - start) / 550));
      current = from + (to - from) * (1 - (1 - t) ** 3);
      draw();
      if (t < 1) id = requestAnimationFrame(frame);
    }
    id = requestAnimationFrame(frame);
  }
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    if (visible) set(goal, false);
  }).observe(canvas);
  new ResizeObserver(draw).observe(canvas);
  document.addEventListener("visibilitychange", () => {
    if (visible) set(goal, false);
  });
  return set;
}

// Two envelopes illustrate a quiet phrase and a loud score, without playing audio.
function waveform(ctx: CanvasRenderingContext2D, w: number, h: number, night: number) {
  const gradient = ctx.createLinearGradient(0, 0, w, 0);
  for (const [pos, color] of [
    [0, grey],
    [0.28, white],
    [0.5, white],
    [0.72, white],
    [1, grey],
  ] as const)
    gradient.addColorStop(pos, color);
  ctx.fillStyle = ctx.strokeStyle = gradient;
  for (let layer = 0; layer < 62; layer++) {
    const z = layer / 62;
    ctx.globalAlpha = 0.045 + 0.17 * z;
    ctx.beginPath();
    for (let x = 0; x <= w; x += 4) {
      const t = x / w;
      const low = Math.exp(-(((t - 0.25) * 6) ** 2)) * (0.23 + 0.42 * night);
      const high = Math.exp(-(((t - 0.76) * 6.7) ** 2)) * (1 - 0.34 * night);
      const amp = (low + high) * h * 0.43;
      const y =
        h / 2 +
        amp * (0.7 * Math.sin(t * 24 + z * 4) + 0.25 * Math.cos(t * 48 - z * 7) + 0.17 * Math.sin(t * 16 + z * 3));
      ctx.lineTo(x, y);
    }
    ctx.stroke();
  }
  ctx.globalAlpha = 0.65;
  for (let x = 0; x < w; x += 4) {
    const t = x / w;
    const amp = (t < 0.5 ? 0.15 + night * 0.36 : 1 - night * 0.38) * Math.sin(t * tau) ** 2;
    const size = (0.5 + 0.45 * Math.cos(x * 4.58)) * amp * h * 0.27;
    ctx.fillRect(x, h / 2 - size, 0.85, 2 * size + 1);
  }
}

function mix(ctx: CanvasRenderingContext2D, w: number, h: number, speech: number) {
  const r = w * 0.4;
  ctx.translate(w * 0.5, h * 0.5);
  ctx.strokeStyle = "#ffffff24";
  for (let i = 1; i <= 5; i++) {
    ctx.beginPath();
    ctx.arc(0, 0, i * r * 0.2, 0, tau);
    ctx.stroke();
  }
  for (let i = 0; i < 144; i++) {
    const a = (i * tau) / 144;
    ctx.fillStyle = i % 12 === 0 ? "#ffffff" : "#ffffff55";
    ctx.rotate(a);
    ctx.fillRect(0, r * 1.14, 1, i % 12 ? 4 : 12);
    ctx.rotate(-a);
  }
  ctx.globalCompositeOperation = "lighter";
  for (let line = 0; line <= 74; line++) {
    const t = line / 74;
    ctx.fillStyle = t < 0.45 ? grey : white;
    for (let i = 0; i < 196; i++) {
      const a = (i * tau) / 196;
      const v = Math.cos(a);
      const lobe = Math.max(0, v) ** 12;
      const surround = Math.max(0, -v) ** 1.6;
      const distance =
        r *
        (0.26 +
          (0.32 + speech * 0.32) * lobe +
          (0.44 - speech * 0.26) * surround +
          0.11 * Math.sin(5 * a + t * 6) +
          0.055 * Math.sin(t * 11 + a * 3) +
          0.16 * t);
      ctx.globalAlpha = 0.17 + 0.51 * (0.5 + 0.5 * Math.cos(4 * t + 3 * a)) ** 4;
      ctx.fillRect(Math.sin(a) * distance, -Math.cos(a) * distance, 1.4, 1.4);
    }
  }
  ctx.fillStyle = "white";
  ctx.globalAlpha = 1;
  ctx.beginPath();
  ctx.arc(0, 0, 4, 0, tau);
  ctx.fill();
}

export function setupFeatures(reduced: MediaQueryList) {
  const get = <T extends HTMLElement = HTMLElement>(s: string) => document.querySelector<T>(s)!;
  const mode = signal(reduced);
  get("#picture .seg").addEventListener("change", () => {
    const index = Array.from(document.querySelectorAll("#picture [role=tab]")).findIndex(
      (b) => b.ariaSelected === "true",
    );
    mode(index);
  });
  const compare = get<HTMLInputElement>(".compare input");
  compare.oninput = () => get(".compare").style.setProperty("--mark", compare.value + "%");
  const rate = get(".rate-controls output");
  const refresh = cadence(reduced);
  get(".rate-controls .seg").addEventListener("change", () => {
    const even = get(".rate-controls button").ariaChecked === "false";
    get(".film-strip").classList.toggle("uneven", !even);
    rate.textContent = (even ? rate.dataset.even : rate.dataset.odd)!;
    refresh(even ? 120 : 60);
  });
  const tracks = get(".track-list");
  tracks.addEventListener("change", () => {
    get(".remembered output").textContent = get('.track-list [aria-checked="true"] b').textContent;
  });
  const swap = get(".swap");
  swap.ariaPressed = "false";
  swap.onclick = () => {
    swap.ariaPressed = String(get(".translation [aria-live]").classList.toggle("swapped"));
  };

  // Light in WebGL2 where it runs, the 2D drawings where it does not.
  const night =
    nightLight(get<HTMLCanvasElement>(".wave canvas"), reduced) ?? illustration(".wave canvas", waveform, reduced);
  // (illustration() looks the canvas up again: a failed WebGL attempt swaps in a fresh one.)
  const speech =
    speechLight(get<HTMLCanvasElement>(".field-mix canvas"), reduced) ??
    illustration(".field-mix canvas", mix, reduced);
  for (const button of document.querySelectorAll<HTMLButtonElement>(".switch")) {
    button.onclick = () => {
      const active = button.ariaChecked !== "true";
      button.ariaChecked = String(active);
      if (button.closest("#night")) night(+active);
      else {
        speech(+active);
        get(".mix-data span:first-child output").textContent = active ? "+3" : "−3";
        get(".mix-data span:last-child output").textContent = active ? "−6" : "−3";
      }
    };
  }
  const film = films(reduced);
  const skip = get(".skip");
  const progress = get<HTMLProgressElement>("progress");
  skip.onclick = () => {
    const skipped = progress.value === 42;
    progress.value = skipped ? 138 : 42;
    get(".skip-time output").textContent = skipped ? "02:18" : "00:42";
    const label = get(".skip-time span:last-child");
    label.textContent = label.dataset[skipped ? "scene" : "intro"]!;
    skip.textContent = skip.dataset[skipped ? "undo" : "skip"]!;
    film(get(".episode .film"), skipped ? "orbit" : "spiral");
  };
  loupe(reduced);
  fit();
}

/** Over the comparison, a loupe shows both renderings four times larger, a block per pixel. */
function loupe(reduced: MediaQueryList) {
  const compare = document.querySelector<HTMLElement>(".compare")!;
  const [right, left] = Array.from(compare.querySelectorAll("img"));
  const lens = document.createElement("div");
  lens.className = "loupe";
  lens.setAttribute("aria-hidden", "true");
  const a = lens.appendChild(document.createElement("div"));
  const b = lens.appendChild(document.createElement("div"));
  compare.append(lens);
  // The full images load on the first hover, not for visitors who never use the loupe.
  let loaded = false;
  const zoom = 4;
  compare.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse" || reduced.matches) return;
    if (!loaded) {
      loaded = true;
      a.style.backgroundImage = `url("${right.getAttribute("src")}")`;
      b.style.backgroundImage = `url("${left.getAttribute("src")}")`;
    }
    const r = compare.getBoundingClientRect();
    const x = e.clientX - r.left,
      y = e.clientY - r.top;
    // object-fit: cover keeps the 2.4:1 still filling the box.
    const scale = Math.max(r.width / right.naturalWidth, r.height / right.naturalHeight) || r.width / 960;
    const w = right.naturalWidth * scale,
      h = right.naturalHeight * scale;
    const ox = (r.width - w) / 2,
      oy = (r.height - h) / 2;
    const size = `${w * zoom}px ${h * zoom}px`;
    const pos = `${110 - (x - ox) * zoom}px ${110 - (y - oy) * zoom}px`;
    for (const d of [a, b]) {
      d.style.backgroundSize = size;
      d.style.backgroundPosition = pos;
    }
    const mark = (parseFloat(getComputedStyle(compare).getPropertyValue("--mark")) / 100) * r.width;
    // Over the handle, or while dragging, the lens hides. The handle itself sits above the
    // lens (features.css), so it stays in sight as the pointer comes near.
    if (e.buttons || Math.hypot(x - mark, y - r.height / 2) < 32 + 8) {
      lens.classList.remove("on");
      return;
    }
    lens.style.setProperty("--cut", `${Math.max(0, Math.min(220, 110 + (mark - x) * zoom))}px`);
    lens.style.left = x + "px";
    lens.style.top = y + "px";
    lens.classList.add("on");
  });
  compare.addEventListener("pointerleave", () => lens.classList.remove("on"));
  compare.addEventListener("pointerdown", () => lens.classList.remove("on"));
  // The keyboard moves the divider without the pointer: the loupe would show the old split.
  compare.querySelector("input")!.addEventListener("input", () => lens.classList.remove("on"));
}

/** "Free" is set as wide as the page. */
function fit() {
  const title = document.querySelector<HTMLElement>("#free .hero-title")!;
  const box = title.closest<HTMLElement>(".wrap")!;
  let last = -1;
  function size() {
    const style = getComputedStyle(box);
    const room = box.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
    if (Math.abs(room - last) < 1) return;
    last = room;
    // Measure a copy at a known size, so the page never sees the trial.
    const probe = title.cloneNode(true) as HTMLElement;
    probe.style.cssText = "position:absolute;visibility:hidden;left:0;top:0;font-size:100px";
    box.append(probe);
    const width = probe.getBoundingClientRect().width;
    probe.remove();
    if (width) title.style.fontSize = Math.floor((1000 * room) / width) / 10 + "px";
  }
  // Next frame: resizing the word inside the observer's callback would resize what it observes.
  new ResizeObserver(() => requestAnimationFrame(size)).observe(box);
  document.fonts.ready.then(() => {
    last = -1;
    size();
  });
}
