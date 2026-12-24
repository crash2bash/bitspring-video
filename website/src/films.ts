// Short films play, muted and looping, in place of the stills they start from. Each loads
// only when its section comes near the screen, and pauses when it leaves. For reduced
// motion or a data saver, the first frame stays as a picture. A button on each film stops
// them all, and they stay stopped as you scroll.

const poster = (name: string, [small, large]: number[]) => ({
  src: `/images/${name}-${small}.webp`,
  srcset: `/images/${name}-${small}.webp ${small}w, /images/${name}-${large}.webp ${large}w`,
});

export function films(reduced: MediaQueryList) {
  const boxes = Array.from(document.querySelectorAll<HTMLElement>(".film"));
  const connection = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection;
  const still = () => reduced.matches || !!connection?.saveData;
  const near = new Set<HTMLElement>();
  let stopped = false;
  const sizes = (box: HTMLElement) => box.dataset.sizes!.split(",").map(Number);

  // The smaller file unless the box is noticeably wider than it, counting the pixel ratio.
  function source(box: HTMLElement) {
    const [small, large] = sizes(box);
    const need = box.clientWidth * Math.min(devicePixelRatio, 2);
    return new URL(`/video/${box.dataset.film}-${need > small * 1.15 ? large : small}.mp4`, location.href).href;
  }

  function update(box: HTMLElement) {
    const video = box.querySelector("video")!;
    box.classList.toggle("can-play", !still());
    if (near.has(box) && !still() && !stopped && !document.hidden) {
      const src = source(box);
      if (video.src !== src) {
        box.classList.remove("live");
        video.src = src;
      }
      video.play().catch(() => {});
    } else {
      video.pause();
      if (still()) box.classList.remove("live");
    }
  }

  const watch = new IntersectionObserver(
    (entries) => {
      for (const { target, isIntersecting } of entries) {
        const box = target as HTMLElement;
        if (isIntersecting) near.add(box);
        else near.delete(box);
        update(box);
      }
    },
    { rootMargin: "25% 0px" },
  );
  for (const box of boxes) {
    const video = box.querySelector("video")!;
    // The film covers its poster once it is actually moving.
    video.addEventListener("playing", () => box.classList.add("live"));
    box.querySelector(".film-pause")!.addEventListener("click", () => {
      stopped = !stopped;
      for (const b of boxes) b.querySelector(".film-pause")!.ariaPressed = String(stopped);
      all();
    });
    watch.observe(box);
  }
  function all() {
    boxes.forEach(update);
  }
  reduced.addEventListener("change", all);
  document.addEventListener("visibilitychange", all);

  /** Puts another film in the box, its first frame showing until it plays. */
  return (box: HTMLElement, name: string) => {
    box.dataset.film = name;
    box.classList.remove("live"); // the new poster shows until this film moves, even while stopped
    Object.assign(box.querySelector("img")!, poster(name, sizes(box)));
    update(box);
  };
}
