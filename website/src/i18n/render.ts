import { readFileSync } from "node:fs";
import { INDEXABLE, LINKS, RELEASED, SUPPORT_EMAIL } from "../config.ts";
import { DEFAULT_LOCALE, LOCALES, localeUrl, type Locale } from "./locales.ts";
import type en from "./locales/en.json";

// The BitSpring template syntax: escaped {{text}} and generated <!--@blocks-->.
const escapeHtml = (s: string) =>
  s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
const read = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");

const play =
  '<svg viewBox="0 0 24 24"><path d="M6 4a1 1 0 0 1 1.5-.86l13 8a1 1 0 0 1 0 1.72l-13 8A1 1 0 0 1 6 20Z"/></svg>';
const git =
  '<svg viewBox="0 0 24 24"><path d="M12 .7A11.6 11.6 0 0 0 8.3 23.3c.58.11.79-.25.79-.56v-2.18c-3.23.7-3.91-1.37-3.91-1.37-.53-1.34-1.29-1.69-1.29-1.69-1.05-.72.08-.7.08-.7 1.17.08 1.78 1.2 1.78 1.2 1.03 1.77 2.71 1.26 3.38.97.1-.75.4-1.26.74-1.55-2.58-.29-5.29-1.29-5.29-5.74 0-1.27.45-2.3 1.2-3.12-.12-.29-.52-1.48.11-3.08 0 0 .98-.31 3.2 1.19 1.9-.53 4.04-.53 5.94 0 2.21-1.5 3.19-1.19 3.19-1.19.64 1.6.24 2.79.12 3.08.75.82 1.19 1.85 1.19 3.12 0 4.46-2.72 5.44-5.31 5.73.42.36.79 1.07.79 2.16v3.17c0 .31.21.68.8.56A11.6 11.6 0 0 0 12 .7Z"/></svg>';

const sections = [
  "picture",
  "player",
  "upscale",
  "cadence",
  "tracks",
  "subtitles",
  "night",
  "speech",
  "series",
  "intro",
  "tv",
  "formats",
  "faq",
];
// A short film over its first frame; films.ts plays it near the screen. Sizes are the widths
// encoded, small and large; the box keeps the page's own aspect ratio and crops the film.
const film = (name: string, [small, large] = [960, 1920], sizes = "100vw") =>
  `<div class="still film" data-film="${name}" data-sizes="${small},${large}">` +
  `<img alt="" loading="lazy" decoding="async" width="${large}" height="${large / 2}" sizes="${sizes}"
  src="/images/${name}-${small}.webp" srcset="/images/${name}-${small}.webp ${small}w, /images/${name}-${large}.webp ${large}w">` +
  `<video muted loop playsinline disablepictureinpicture disableremoteplayback preload="none" aria-hidden="true"></video>` +
  `<button class="film-pause" aria-pressed="false" aria-label="{{pauseFilms}}"><svg viewBox="0 0 24 24" aria-hidden="true">` +
  `<path class="pause" d="M8 5v14M16 5v14"/><path class="play" d="M7 4.5v15L19.5 12Z"/></svg></button></div>`;

function screenshot(name: string, alt: string) {
  const src = "/images/" + name + "-";
  return `<img src="${src}1600.webp" srcset="${src}800.webp 800w, ${src}1600.webp 1600w, ${src}2560.webp 2560w"
    sizes="(min-width: 1360px) 1248px, 92vw" width="2560" height="1600" alt="${alt}" loading="lazy" decoding="async">`;
}

function tabs(id: string, label: string, names: string[]) {
  return `<div class="seg" role="tablist" aria-label="${label}"><span class="seg-pill"></span>${names
    .map(
      (name, i) =>
        `<button role="tab" aria-selected="${i === 0}" id="${id}-tab-${i}" aria-controls="${id}-${i}">${name}</button>`,
    )
    .join("")}</div>`;
}

const panel = (id: string, i: number, html: string) =>
  `<div role="tabpanel" id="${id}-${i}" aria-labelledby="${id}-tab-${i}" ${i ? "hidden" : ""}>${html}</div>`;

function signalPath(t: typeof en, i: number) {
  const [file, effect, display, caption] = t.data[i];
  const steps = [
    [i === 2 ? "SDR" : "HDR10", file],
    [`<img src="/apple-touch-icon.png" alt="" width="76" height="76">`, effect],
    [i === 0 ? "HDR10" : "SDR", display],
  ];
  return panel(
    "mode",
    i,
    `<ol class="path" dir="ltr">${steps
      .map(
        ([value, detail], n) => `<li>
    <h3>${t.steps[n]}</h3><div class="value">${value}</div><span>${detail}</span>
    </li>`,
      )
      .join("")}</ol><p class="explain">${caption}</p>`,
  );
}

function article(t: typeof en, page: string) {
  const contact = SUPPORT_EMAIL
    ? `<h2>${t.emailSupport}</h2><p><a dir="ltr" href="mailto:${SUPPORT_EMAIL}">${SUPPORT_EMAIL}</a></p>`
    : "";
  const body = {
    "support/": `${contact}<h2>${t.help[0]}</h2><p>${t.help[1]}</p><p>${t.help[2]}</p><a class="btn btn-primary" href="{{github}}/issues">GitHub Issues ↗</a>`,
    "privacy/":
      t.policy.map(([heading, body]) => `<h2>${heading}</h2><p>${body.replace(
        "~/Library/Containers/app.bitspring.video",
        '<code dir="ltr">~/Library/Containers/app.bitspring.video</code>',
      )}</p>`).join("") +
      '<a href="{{home}}support/">{{support}}</a>',
    "credits/": `<h2>{{art}}</h2><p><a href="https://mango.blender.org/about/">Tears of Steel</a> (2012)<br>
      (CC) Blender Foundation | <a href="https://mango.blender.org/sharing/">mango.blender.org</a><br>
      <a href="https://creativecommons.org/licenses/by/3.0/">Creative Commons Attribution 3.0 (CC BY 3.0)</a></p>
      <p>{{edits}}</p>
      <p>Android TV:<br>
      Sintel (2010) © copyright Blender Foundation | <a href="https://durian.blender.org/sharing/">durian.blender.org</a><br>
      Big Buck Bunny (c) copyright 2008, Blender Foundation / <a href="https://peach.blender.org/about/">www.bigbuckbunny.org</a><br>
      Caminandes: Gran Dillama (2013) © Blender Foundation | <a href="https://caminandes.com/">caminandes.com</a><br>
      <a href="https://creativecommons.org/licenses/by/3.0/">Creative Commons Attribution 3.0 (CC BY 3.0)</a></p>
      <h2>{{code}}</h2><p>{{licenses}}</p>
      <p><a href="{{github}}">BitSpring Video</a> · <a href="{{github}}/blob/main/LICENSE">GNU GPL 3</a> · <a href="/licenses/site.txt">MIT</a> · <a href="/licenses/lenis.txt">Lenis</a> ·
      <a href="/licenses/roboto-flex.txt">Roboto Flex</a></p><p>{{trademarks}}</p>`,
  }[page];
  return `<article class="prose wrap"><h1>{{heading}}</h1>${body}</article>`;
}

export function renderPage(template: string, locale: Locale, { site, page }: { site: string; page: string }) {
  const dict = JSON.parse(read(`./locales/${locale.path || "en"}.json`)) as typeof en;
  // Escape the leaves before interpolating arrays into repeated blocks.
  const t: typeof en = JSON.parse(JSON.stringify(dict, (_, v) => (typeof v === "string" ? escapeHtml(v) : v)));
  const addr = (l: Locale) => localeUrl(l) + page;
  const heading = { "support/": t.support, "privacy/": t.privacy, "credits/": t.credits }[page] || "";
  // The recorded UI is available in English and Russian.
  const shotLang = locale.tag === "ru" ? "ru" : "en";
  // The dub in the track example is in the page's language (Russian on English pages).
  const dubCode = locale.tag === "en" ? "RU" : locale.tag.split("-")[0].toUpperCase();
  const strings: Record<string, unknown> = {
    ...t,
    heading,
    tag: locale.tag,
    codeLabel: locale.tag.toUpperCase(),
    pageTitle: page ? heading + " — BitSpring Video" : t.title,
    pageDescription: page
      ? { "support/": t.help[1], "privacy/": t.policy[0][1], "credits/": t.licenses }[page]
      : t.description,
    origin: site,
    ogImage: `share-${shotLang}.jpg`,
    // The subtitle demo: the page's own language over the English original (Russian on English pages).
    subTop: locale.tag === "en" ? "Небо танцует." : t.subtitleLine,
    subLang: locale.tag === "en" ? "ru" : locale.tag,
    dir: locale.dir ?? "ltr",
    canonical: site + addr(locale),
    home: localeUrl(locale),
    robots: INDEXABLE ? "index, follow" : "noindex, nofollow",
    github: LINKS.github,
    musicURL: LINKS.music,
    playURL: LINKS.googlePlay,
    primary: RELEASED ? escapeHtml(LINKS.macAppStore) : localeUrl(locale) + "#player",
    audioChoice: t.trackChoices[0],
    primaryLabel: RELEASED ? t.store : t.explore,
  };
  const blocks: Record<string, string> = {
    redirect:
      locale !== DEFAULT_LOCALE
        ? ""
        : `<script>try{const p=localStorage.getItem("bsv.lang"); if(p&&${JSON.stringify(LOCALES.map((l) => l.path))}.includes(p)) location.replace("/"+p+"/${page}"+location.search+location.hash)}catch{}</script>`,
    alternates: [...LOCALES, { ...DEFAULT_LOCALE, tag: "x-default" }]
      .map((l) => `<link rel="alternate" hreflang="${l.tag}" href="${site + addr(l)}">`)
      .join("\n"),
    options: LOCALES.map(
      (l) =>
        `<option value="${addr(l)}" data-path="${l.path}" lang="${l.tag}"${l === locale ? " selected" : ""}>${l.name}</option>`,
    ).join(""),
    actions: `<div class="actions"><div class="cta-row">
      <a class="btn btn-primary" href="{{primary}}">${RELEASED ? "" : play}{{primaryLabel}}</a>
      ${RELEASED ? `<a class="btn" href="#player">${play}{{explore}}</a>` : `<a class="btn" href="{{github}}">${git}{{source}}</a>`}
    </div><p class="note">{{requires}}<br><bdi>Android TV 9+</bdi> · <a href="{{playURL}}">{{googlePlay}}</a></p></div>`,
    tabs: tabs("shot", t.gallery, t.tabs),
    modes: tabs("mode", t.demo, t.modes),
    paths: t.modes.map((_, i) => signalPath(t, i)).join(""),
    shots: ["film", "picture", "tracks"]
      .map((name, i) =>
        panel(
          "shot",
          i,
          `<button class="shot" data-image="${name}-${shotLang}" aria-label="{{zoom}} — ${t.tabs[i]}">${screenshot(`${name}-${shotLang}`, t.alts[i])}<span aria-hidden="true">⤢</span></button><p>${t.captions[i]}</p>`,
        ),
      )
      .join(""),
    chapters: sections
      .map(
        (id, i) =>
          `<a href="{{home}}#${id}"><small>${String(i + 1).padStart(2, "0")}</small>${t.indexNames[i]}</a>`,
      )
      .join(""),
    trackArt: film("daybreak"),
    subArt: film("aurora"),
    seriesArt: film("moonrise"),
    introFilm: film("spiral", [640, 1280], "(min-width: 1100px) 50vw, 100vw"),
    television: `<img class="glow" src="/images/tv-glow.webp" width="64" height="36" alt="" loading="lazy" decoding="async">
      <img class="screen" src="/images/tv-${shotLang}-960.webp" srcset="/images/tv-${shotLang}-960.webp 960w, /images/tv-${shotLang}-1920.webp 1920w"
      sizes="(min-width: 1360px) 1248px, 92vw" width="1920" height="1080" alt="${t.tvAlt}" loading="lazy" decoding="async">`,
    audioTracks: t.trackChoices
      .map(
        (name, i) =>
          `<button role="radio" aria-checked="${i === 0}"><i aria-hidden="true"></i><b>${name}</b><span>${["EN · 5.1", dubCode + " · 2.0", "film.flac"][i]}</span></button>`,
      )
      .join(""),
    queue: t.names
      .map(
        (name, i) =>
          `<li><small>S01E0${i + 1}</small> ${name} <span>${["✓ " + t.watched, "18:34 / 48:20", "51:06"][i]}</span></li>`,
      )
      .join(""),
    formats: t.specs
      .map(
        ([label, values, note]) =>
          `<div><dt>${label}</dt><dd>${values}${note ? `<p class="note">${note}</p>` : ""}</dd></div>`,
      )
      .join(""),
    faq: t.questions
      .map(([q, a]) => `<details class="faq-item"><summary><h3>${q}</h3></summary><p>${a}</p></details>`)
      .join(""),
  };
  return template
    .replace("<!--@content-->", () =>
      page ? article(t, page) : read("../home.html").replace("<!--features-->", read("../features.html")),
    )
    .replace(/<!--@(\w+)-->/g, (_, key: string) => {
      if (!(key in blocks)) throw new Error("Missing block " + key);
      return blocks[key];
    })
    .replace(/\{\{(\w+)\}\}/g, (_, key: string) => {
      const text = strings[key];
      if (typeof text !== "string") throw new Error("Missing translation " + key);
      return text;
    });
}
