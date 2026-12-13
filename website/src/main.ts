import "@fontsource-variable/roboto-flex/standard.css";
import { smoothScroll } from "./scroll";
import "./style.css";
import "./features.css";
import { setupFeatures } from "./features";
import { clamp, smooth } from "./field-state";
import { brightest, createShot } from "./scene";

const $ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) =>
  root.querySelector(sel) as T;
const $$ = <T extends Element = HTMLElement>(sel: string, root: ParentNode = document) =>
  Array.from(root.querySelectorAll(sel)) as T[];
function segmented(
  root: HTMLElement,
  attr: "aria-selected" | "aria-checked",
  onPick: (b: HTMLButtonElement) => void,
) {
  const buttons = $$<HTMLButtonElement>("button", root);
  const place = () => {
    const b = buttons.find((x) => x.getAttribute(attr) === "true")!;
    if (!root.classList.contains("seg")) return;
    root.style.setProperty("--x", `${b.offsetLeft}px`);
    root.style.setProperty("--w", `${b.offsetWidth}px`);
  };
  const pick = (b: HTMLButtonElement) => {
    root.classList.add("is-placed");
    for (const x of buttons) {
      const on = x === b;
      x.setAttribute(attr, String(on));
      x.tabIndex = on ? 0 : -1;
    }
    place();
    b.scrollIntoView({ block: "nearest", inline: "nearest" });
    onPick(b);
    root.dispatchEvent(new Event("change"));
  };
  // Labels change width as fonts arrive and when the window resizes.
  new ResizeObserver(place).observe(root);
  document.fonts.ready.then(place);
  buttons.forEach((b, i) => {
    b.tabIndex = b.getAttribute(attr) === "true" ? 0 : -1;
    b.addEventListener("click", () => pick(b));
    b.addEventListener("keydown", (e) => {
      // Right to left, the next option sits to the left, so the horizontal arrows swap.
      const back = getComputedStyle(root).direction === "rtl" ? -1 : 1;
      const step = ({ ArrowRight: back, ArrowDown: 1, ArrowLeft: -back, ArrowUp: -1 } as Record<string, number>)[e.key];
      if (!step && e.key !== "Home" && e.key !== "End") return;
      e.preventDefault();
      const next =
        e.key === "Home"
          ? buttons[0]
          : e.key === "End"
            ? buttons[buttons.length - 1]
            : buttons[(i + step + buttons.length) % buttons.length];
      pick(next);
      next.focus();
    });
  });
  return pick;
}

const nav = $(".nav");
const burger = $(".burger");
function menu(show: boolean) {
  nav.classList.toggle("open", show);
  burger.setAttribute("aria-expanded", String(show));
  if (show) $(".nav-links a").focus({ preventScroll: true });
}
burger.onclick = () => menu(!nav.classList.contains("open"));
nav.addEventListener("focusout", (e) => {
  if (!nav.contains(e.relatedTarget as Node) && e.relatedTarget) menu(false);
});
document.addEventListener("click", (e) => {
  if (!burger.contains(e.target as Node)) menu(false);
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && nav.classList.contains("open")) {
    menu(false);
    burger.focus();
  }
});
function header() {
  nav.classList.toggle("is-solid", scrollY > 24);
}
window.addEventListener("scroll", header, { passive: true });
header();

const lang = $<HTMLSelectElement>(".lang-select");
lang.onchange = () => {
  try {
    localStorage.setItem("bsv.lang", lang.selectedOptions[0].dataset.path || "");
  } catch {}
  const section = $$("main>section")
    .filter((s) => s.getBoundingClientRect().top <= innerHeight * 0.4)
    .at(-1);
  const hash = section && section.id !== "hero" ? "#" + section.id : "";
  location.href = lang.value + location.search + hash;
};

for (const group of $$(".seg[role=tablist]")) {
  segmented(group, "aria-selected", (button) => {
    for (const tab of $$("button", group)) {
      const panel = document.getElementById(tab.getAttribute("aria-controls")!)!;
      panel.hidden = tab !== button;
      if (!panel.hidden && !reduced.matches) panel.animate([{ opacity: 0.5 }, { opacity: 1 }], { duration: 320 });
    }
  });
}

const reduced = matchMedia("(prefers-reduced-motion: reduce)");
smoothScroll(reduced);
const chapters = $<HTMLDialogElement>(".chapters");
$(".chapter-open").onclick = () => chapters.showModal();
$(".dismiss").onclick = () => chapters.close();
chapters.addEventListener("click", (e) => {
  if (e.target === chapters || (e.target as Element).closest("a")) chapters.close();
});
playhead();
if ($("#hero")) {
  gallery();
  frames();
  setupFeatures(reduced);
  for (const group of $$('[role="radiogroup"]')) {
    segmented(group, "aria-checked", () => {});
  }
}

function gallery() {
  const dialog = $<HTMLDialogElement>(".gallery dialog");
  const zoom = $<HTMLImageElement>(".gallery dialog img");
  for (const button of $$(".shot")) {
    button.onclick = () => {
      zoom.src = "/images/" + button.dataset.image + "-2560.webp";
      zoom.alt = $<HTMLImageElement>("img", button).alt;
      dialog.showModal();
      const pan = $(".pan");
      pan.scrollLeft = (pan.scrollWidth - pan.clientWidth) * (button.dataset.image!.startsWith("picture") ? 0.78 : 0.5);
      pan.scrollTop = 0;
    };
  }
  $(".close").onclick = () => dialog.close();
  dialog.onclick = (e) => {
    if (e.target === dialog || e.target === zoom) dialog.close();
  };
}

function frames() {
  const stamps = ["00:00:24:03", "00:00:37:20", "00:05:46:11", "00:06:02:22", "00:08:21:04"];
  const slider = $<HTMLInputElement>(".scrub");
  const poster = $<HTMLImageElement>("#poster");
  const hero = $("#hero"),
    stage = $(".stage"),
    copy = $(".hero-copy"),
    cinema = $(".cinema");
  let show = (_: HTMLImageElement, _fresh = true) => {};
  async function select(index: number) {
    slider.value = String(index);
    slider.style.setProperty("--pos", ((index - 1) / 4) * 100 + "%");
    const time = stamps[index - 1];
    $(".time").textContent = time;
    slider.setAttribute("aria-valuetext", time);
    const img = new Image();
    img.sizes = "100vw";
    img.srcset = "/images/frame" + index + "-960.webp 960w, /images/frame" + index + "-1920.webp 1920w";
    try {
      await img.decode();
    } catch {
      return;
    }
    if (+slider.value !== index) return;
    poster.srcset = img.srcset;
    const plain = await native(img.currentSrc).catch(() => null);
    // A later scrub may have finished first: never upload a superseded frame.
    if (plain && +slider.value === index && poster.srcset === img.srcset) show(plain);
  }
  // A responsive image reports density-corrected dimensions; WebGL needs the file's own pixels.
  async function native(src: string) {
    const plain = new Image();
    plain.src = src;
    await plain.decode();
    return plain;
  }
  slider.oninput = () => select(+slider.value);
  $$(".frame-controls button").forEach(
    (btn, i) => (btn.onclick = () => select(((+slider.value + (i ? 0 : 3)) % 5) + 1)),
  );
  const still = () => cinema.classList.add("still");
  const navInfo = navigator as Navigator & { connection?: { saveData: boolean }; deviceMemory?: number };
  if (
    reduced.matches ||
    navInfo.connection?.saveData ||
    (navInfo.deviceMemory ?? 8) < 4 ||
    navigator.hardwareConcurrency <= 2
  )
    return still();
  const canvas = $<HTMLCanvasElement>(".cinema canvas");
  const gl = canvas.getContext("webgl2", {
    alpha: false,
    antialias: false,
    depth: false,
    failIfMajorPerformanceCaveat: true,
  });
  if (!gl) return still();
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  if (
    info &&
    /swiftshader|llvmpipe|softpipe|software|basic render driver/i.test(gl.getParameter(info.UNMASKED_RENDERER_WEBGL))
  )
    return still();
  let shot: ReturnType<typeof createShot>;
  try {
    shot = createShot(gl);
  } catch {
    return still();
  }

  // Large screens get the camera move: the hero becomes a tall track with a sticky stage.
  const large = matchMedia("(min-width: 951px) and (min-height: 701px)");
  const layout = () => hero.classList.toggle("enhanced", large.matches && !reduced.matches && !lost);
  const state = {
    zoom: 0,
    decode: 0,
    frame: 0,
    dim: 0,
    loupe: 0,
    mouse: [0.5, 0.5] as [number, number],
    focus: [0.5, 0.5] as [number, number],
  };
  const aim = { x: 0.5, y: 0.5, loupe: 0 };
  const tick24 = 1000 / 24;
  let decodeFrom = -1,
    beat = -1,
    before = 0,
    progress = -1,
    raf = 0,
    visible = false,
    lost = false,
    dirty = true;
  layout();
  large.addEventListener("change", layout);

  let uploaded = "";
  show = (img, fresh = true) => {
    if (lost) return;
    uploaded = img.src;
    shot.show(img);
    state.focus = brightest(img);
    if (fresh) {
      state.decode = 0;
      decodeFrom = Math.floor(performance.now() / tick24);
    }
    cinema.classList.add("active");
    dirty = true;
    wake();
  };

  function scroll() {
    const p = hero.classList.contains("enhanced")
      ? clamp(-hero.getBoundingClientRect().top / (hero.offsetHeight - stage.offsetHeight))
      : 0;
    if (p === progress) return;
    progress = p;
    state.zoom = smooth(p / 0.88);
    state.dim = smooth((p - 0.8) / 0.2);
    const out = smooth((p - 0.04) / 0.34);
    stage.style.setProperty("--out", out.toFixed(4));
    copy.style.visibility = out >= 1 ? "hidden" : "";
    dirty = true;
  }

  function tick(now: number) {
    raf = 0;
    if (!visible || document.hidden || lost) return;
    raf = requestAnimationFrame(tick);
    // Grain and decoding advance on the beat of film, 24 times a second.
    const b = Math.floor(now / tick24);
    if (b !== beat) {
      beat = b;
      state.frame = b % 240;
      dirty = true;
      if (decodeFrom >= 0) {
        state.decode = clamp((b - decodeFrom) / 34);
        if (state.decode >= 1) decodeFrom = -1;
      }
    }
    const ease = 1 - Math.exp(-Math.min(50, now - before) / 110);
    before = now;
    const [mx, my] = state.mouse;
    const nx = mx + (aim.x - mx) * ease,
      ny = my + (aim.y - my) * ease,
      nl = state.loupe + (aim.loupe - state.loupe) * ease;
    if (Math.abs(nx - mx) + Math.abs(ny - my) + Math.abs(nl - state.loupe) > 1e-4) dirty = true;
    state.mouse = [nx, ny];
    state.loupe = nl;
    scroll();
    if (dirty) {
      shot.draw(state);
      dirty = false;
    }
  }
  function wake() {
    if (!raf && visible && !document.hidden && !lost) raf = requestAnimationFrame(tick);
  }

  stage.addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse") return;
    const r = stage.getBoundingClientRect();
    aim.x = (e.clientX - r.left) / r.width;
    aim.y = 1 - (e.clientY - r.top) / r.height;
    // Text and controls stay readable: the loupe rests while the pointer is over them.
    aim.loupe = (e.target as Element).closest("a,button,input,p,h1,output") ? 0 : 1;
    if (state.loupe < 0.01) state.mouse = [aim.x, aim.y];
    wake();
  });
  stage.addEventListener("pointerleave", () => (aim.loupe = 0));
  document.addEventListener("visibilitychange", wake);
  window.addEventListener("scroll", wake, { passive: true });
  new ResizeObserver(() => {
    dirty = true;
    wake();
  }).observe(cinema);
  reduced.addEventListener("change", () => {
    if (reduced.matches) reset();
  });
  function reset() {
    lost = true;
    layout();
    cinema.classList.remove("active");
    copy.removeAttribute("style");
    stage.removeAttribute("style");
    still();
  }
  canvas.addEventListener("webglcontextlost", reset);
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    wake();
  }).observe(stage);

  poster.decode().then(() => native(poster.currentSrc).then((first) => show(first)), reset);
  // A wider window can make the browser pick the larger file: show it without a new decode.
  poster.addEventListener("load", () => {
    if (!uploaded || poster.currentSrc === uploaded) return;
    native(poster.currentSrc).then(
      (img) => img.src === poster.currentSrc && show(img, decodeFrom >= 0),
      () => {},
    );
  });
}

/** The header's bottom edge is a scrubber: a tick per chapter and a playhead for the page. */
function playhead() {
  const bar = $(".playhead");
  const now = $(".chapter-open .now");
  const links = $$<HTMLAnchorElement>(".chapter-list a");
  const chapters = links
    .map((a, i) => ({
      section: document.getElementById(a.hash.slice(1)),
      name: String(i + 1).padStart(2, "0") + " " + (a.lastChild?.textContent ?? ""),
    }))
    .filter((c): c is { section: HTMLElement; name: string } => !!c.section);
  if (!chapters.length) {
    bar.hidden = true;
    return;
  }
  const ticks = chapters.map(() => bar.appendChild(document.createElement("b")));
  let scheduled = false;
  function place() {
    const max = document.documentElement.scrollHeight - innerHeight;
    chapters.forEach((c, i) => {
      const top = c.section.getBoundingClientRect().top + scrollY;
      ticks[i].style.left = (100 * Math.min(1, top / max)).toFixed(3) + "%";
    });
    update();
  }
  function update() {
    scheduled = false;
    const max = document.documentElement.scrollHeight - innerHeight;
    bar.style.setProperty("--p", clamp(scrollY / max).toFixed(4));
    const current = chapters.filter((c) => c.section.getBoundingClientRect().top < innerHeight * 0.4).at(-1);
    now.textContent = current ? current.name : "";
  }
  window.addEventListener(
    "scroll",
    () => {
      if (!scheduled) {
        scheduled = true;
        requestAnimationFrame(update);
      }
    },
    { passive: true },
  );
  new ResizeObserver(() => requestAnimationFrame(place)).observe(document.body);
  document.fonts.ready.then(place);
}
