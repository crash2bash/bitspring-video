import Lenis from "lenis";
import "lenis/dist/lenis.css";

export function smoothScroll(reduced: MediaQueryList) {
  let lenis: Lenis | undefined;
  let frame = 0;
  const advance = (time: number) => {
    lenis?.raf(time);
    frame = lenis?.isSmooth ? requestAnimationFrame(advance) : 0;
  };
  // Don't keep a ticker running while the reader watches a still frame.
  function wake() {
    if (!lenis || frame) return;
    lenis.time = 0;
    frame = requestAnimationFrame(advance);
  }
  function setup() {
    cancelAnimationFrame(frame);
    frame = 0;
    lenis?.destroy();
    lenis = undefined;
    if (reduced.matches) return;
    lenis = new Lenis({ lerp: 0.09, wheelMultiplier: 0.9, smoothWheel: true, syncTouch: false });
    lenis.on("virtual-scroll", ({ event }) => {
      if (event.type === "wheel") wake();
    });
    if (document.querySelector("dialog[open]")) lenis.stop();
  }
  setup();
  reduced.addEventListener("change", setup);
  document.addEventListener("click", (e) => {
    if (!lenis || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = (e.target as Element).closest<HTMLAnchorElement>("a[href]");
    if (!a || a.target || !a.hash || a.origin !== location.origin || a.pathname !== location.pathname) return;
    const target = document.getElementById(a.hash.slice(1));
    if (!target) return;
    e.preventDefault();
    a.closest("dialog")?.close();
    lenis.start();
    if (location.hash !== a.hash) history.pushState(null, "", a.hash);
    lenis.scrollTo(target, {
      duration: 1.28,
      easing: (t) => 1 - Math.pow(1 - t, 4),
      onComplete() {
        if (!target.hasAttribute("tabindex")) target.tabIndex = -1;
        target.focus({ preventScroll: true });
      },
    });
    wake();
  });
  for (const dialog of document.querySelectorAll("dialog")) {
    dialog.addEventListener("beforetoggle", (e) => {
      if ((e as ToggleEvent).newState === "open") lenis?.stop();
      else lenis?.start();
    });
    dialog.addEventListener("close", () => lenis?.start());
  }
}
