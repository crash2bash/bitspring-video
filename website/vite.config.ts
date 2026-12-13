import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { defineConfig, type Plugin } from "vite";

import { SITE_URL } from "./src/config.ts";
import { DEFAULT_LOCALE, LOCALES, localeUrl } from "./src/i18n/locales.ts";
import { renderPage } from "./src/i18n/render.ts";

/** Page templates, by their path below a language root. */
const PAGES = ["", "support/", "privacy/", "credits/"];
const LOCALE_PATH = "[a-z]{2}(?:-[a-z]+)?";

/** Every page in every language, each listing its translations (the same set as the hreflang
 *  links in the pages), so search engines find all languages without crawling the switcher. */
function sitemap(): string {
  const loc = (l: (typeof LOCALES)[number], page: string) => `${SITE_URL}${localeUrl(l)}${page}`;
  const entries = PAGES.flatMap((page) => {
    const alternates = [
      ...LOCALES.map((l) => `    <xhtml:link rel="alternate" hreflang="${l.tag}" href="${loc(l, page)}"/>`),
      `    <xhtml:link rel="alternate" hreflang="x-default" href="${loc(DEFAULT_LOCALE, page)}"/>`,
    ].join("\n");
    return LOCALES.map((l) => `  <url>\n    <loc>${loc(l, page)}</loc>\n${alternates}\n  </url>`);
  });
  return [
    `<?xml version="1.0" encoding="UTF-8"?>`,
    `<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">`,
    ...entries,
    `</urlset>`,
    ``,
  ].join("\n");
}

/** One static page per language and template: "/", "/privacy/", "/ru/", "/ru/privacy/", … */
function i18nPages(): Plugin {
  return {
    name: "i18n-pages",
    enforce: "post",
    configureServer(server) {
      const root = server.config.root;
      server.watcher.add(resolve(root, "src/i18n/locales"));

      server.watcher.on("change", (file) => {
        if (file.endsWith(".json") && file.includes("/i18n/locales/")) server.ws.send({ type: "full-reload" });
      });
      server.middlewares.use(async (req, res, next) => {
        const url = (req.url ?? "/").split("?")[0];
        // "/ru" or "/privacy" without the trailing slash: redirect like the host will.
        if (!url.endsWith("/") && !url.includes(".") && /^\/[\w-]+(\/[\w-]+)?$/.test(url)) {
          const [, a, b] = url.split("/");
          const isPage = (s: string | undefined) => s !== undefined && PAGES.includes(`${s}/`);
          const isLocale = (s: string | undefined) => LOCALES.some((l) => l.path === s);
          if ((b === undefined && (isPage(a) || isLocale(a))) || (isLocale(a) && isPage(b))) {
            res
              .writeHead(301, { Location: `${url}/${req.url?.includes("?") ? "?" + req.url.split("?")[1] : ""}` })
              .end();
            return;
          }
        }
        const m = url.match(new RegExp(`^/(?:(${LOCALE_PATH})/)?((?:[\\w-]+/)?)(?:index\\.html)?$`));
        if (!m) return next();
        const [, localePath, page] = m;
        const locale = localePath ? LOCALES.find((l) => l.path === localePath) : DEFAULT_LOCALE;
        if (!locale || !PAGES.includes(page)) return next();
        try {
          const template = readFileSync(resolve(root, "index.html"), "utf8");
          const html = await server.transformIndexHtml(
            url,
            renderPage(template, locale, { site: SITE_URL, page }),
          );
          res.setHeader("Content-Type", "text/html; charset=utf-8");
          res.end(html);
        } catch (e) {
          next(e);
        }
      });
    },
    // Vite has emitted each template with hashed asset URLs by now; fan them out per language.
    generateBundle(_, bundle) {
      const asset = bundle["index.html"];
      if (!asset || asset.type !== "asset") throw new Error("Missing template");
      const template = String(asset.source);
      for (const page of PAGES) {
        for (const l of LOCALES) {
          const html = renderPage(template, l, { site: SITE_URL, page });
          if (!page && l === DEFAULT_LOCALE) asset.source = html;
          else
            this.emitFile({ type: "asset", fileName: localeUrl(l).slice(1) + page + "index.html", source: html });
        }
      }
      this.emitFile({ type: "asset", fileName: "sitemap.xml", source: sitemap() });
      this.emitFile({
        type: "asset",
        fileName: "robots.txt",
        source: `User-agent: *\nAllow: /\n\nSitemap: ${SITE_URL}/sitemap.xml\n`,
      });
    },
  };
}

export default defineConfig({
  appType: "mpa",
  plugins: [i18nPages()],
  server: { host: "127.0.0.1", port: 5186, strictPort: true },
  build: {
    chunkSizeWarningLimit: 700,
  },
});
