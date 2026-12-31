import assert from "node:assert/strict";
import { preview, runnerImport } from "vite";
import { chromium, webkit } from "playwright";

// Through Vite, so the TypeScript list loads on every Node that Vite supports.
const { LOCALES } = (await runnerImport("/src/i18n/locales.ts")).module;

const server = await preview({ preview: { host: "127.0.0.1", port: 4317 } });
const origin = server.resolvedUrls.local[0];
const widths = [
  [375, 812],
  [768, 1024],
  [1440, 900],
  [1920, 1080],
];
const failures = [];
const released = process.env.RELEASED === "true";
async function layout(p) {
  await p.evaluate(() => document.fonts.ready);
  const bad = await p.evaluate(() => {
    const issues = [];
    if (document.documentElement.scrollWidth > innerWidth) issues.push("page");
    for (const el of document.querySelectorAll(
      "h1,h2,.btn,.seg,.timeline,.nav,.hero-body,.series li,.footer,.prose",
    )) {
      if (!el.clientWidth) continue;
      if (el.scrollWidth > el.clientWidth + 2 || el.getBoundingClientRect().right > innerWidth + 1)
        issues.push(el.className || el.tagName);
    }
    return issues;
  });
  assert.deepEqual(bad, [], p.url() + " at " + p.viewportSize().width + ": " + bad);
}
async function check(browser, lang, width, height) {
  const reduced = width === 768;
  const p = await browser.newPage({
    viewport: { width, height },
    reducedMotion: reduced ? "reduce" : "no-preference",
  });
  p.setDefaultTimeout(6000);
  p.on("pageerror", (e) => failures.push(String(e)));
  p.on("response", (r) => {
    if (r.status() >= 400) failures.push(r.url());
  });
  if (width === 1920)
    await p.addInitScript(() => {
      const get = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (name, ...args) {
        return name.startsWith("webgl") ? null : get.call(this, name, ...args);
      };
    });
  const prefix = lang === "ru" ? "ru/" : "";
  await p.goto(origin + prefix);
  await layout(p);
  const href = await p.locator(".hero-copy .btn-primary").getAttribute("href");
  assert.equal(href, released ? process.env.MAC_APP_STORE_URL : "/" + prefix + "#player");
  assert.equal(await p.locator("html").getAttribute("lang"), lang);
  // No browser asks for the share picture, so a wrong name would go unnoticed.
  const share = new URL(await p.locator('meta[property="og:image"]').getAttribute("content")).pathname;
  assert.equal((await p.request.get(origin + share.slice(1))).headers()["content-type"], "image/jpeg", share);
  assert.equal(await p.locator('a[href*="apps.apple.com"]').count(), released ? 4 : 0);
  if (reduced || width === 1920) assert.equal(await p.locator(".enhanced,.cinema.active").count(), 0);
  await p.locator(".scrub").press("ArrowRight");
  await p.waitForFunction(() => document.querySelector("#poster").currentSrc.includes("frame2"));
  await p.locator(".frame-controls button").first().click();
  await p.waitForFunction(() => document.querySelector("#poster").currentSrc.includes("frame1"));
  assert.equal(await p.locator("html.lenis").count(), reduced ? 0 : 1);
  if (width === 1440 && lang === "ru") {
    await p.evaluate(() => {
      window.samples = [];
      addEventListener("scroll", () => window.samples.push(scrollY));
    });
    await p.mouse.wheel(0, 460);
    await p.waitForFunction(
      () => window.samples.length > 3 && !document.documentElement.classList.contains("lenis-smooth"),
    );
    assert.ok(Math.abs((await p.evaluate(() => scrollY)) - 414) < 3);
  }
  if (width < 951) await p.locator(".burger").click();
  await p.locator('nav a[href$="#picture"]').click();
  await p.waitForFunction(
    () =>
      Math.abs(
        document.querySelector("#picture").getBoundingClientRect().top -
          document.querySelector(".nav").offsetHeight,
      ) < 3 && !document.documentElement.classList.contains("lenis-smooth"),
  );
  await p.locator("#mode-tab-0").press("ArrowRight");
  assert.ok(await p.locator("#mode-1").isVisible());
  await p.locator("#mode-tab-1").press("End");
  assert.ok(await p.locator("#mode-2").isVisible());
  for (const n of [0, 1, 2]) {
    await p.locator("#shot-tab-" + n).click();
    await p.locator("#shot-" + n + " img").evaluate((i) => i.decode());
    await p.locator("#shot-" + n + " .shot").click();
    await p.locator("dialog img").evaluate((i) => i.decode());
    await p.keyboard.press("Escape");
    assert.equal(await p.locator(".gallery dialog").isVisible(), false);
  }
  if (width === 1440 || width === 375) {
    if (width < 951) await p.locator(".burger").click();
    await p.locator(".chapter-open").click();
    assert.equal(await p.locator(".chapter-list a").count(), 13);
    await p.locator('.chapter-list a[href$="#upscale"]').click();
    await p.waitForFunction(
      () =>
        Math.abs(
          document.querySelector("#upscale").getBoundingClientRect().top -
            document.querySelector(".nav").offsetHeight,
        ) < 3 && !document.documentElement.classList.contains("lenis-smooth"),
    );
  }
  await p.locator(".compare input").press("ArrowRight");
  assert.equal(await p.locator(".compare input").inputValue(), "47");
  await p.locator("#cadence button").first().click();
  assert.equal(await p.locator(".film-strip.uneven").count(), 1);
  await p.locator(".track-list button").last().click();
  assert.equal(await p.locator(".track-list button").last().getAttribute("aria-checked"), "true");
  assert.equal(
    await p.locator(".remembered output").textContent(),
    await p.locator(".track-list b").last().textContent(),
  );
  await p.locator(".swap").click();
  assert.equal(await p.locator(".translation .swapped").count(), 1);
  for (const section of ["night", "speech"]) {
    const control = p.locator("#" + section + " .switch");
    await control.click();
    assert.equal(await control.getAttribute("aria-checked"), "false");
  }
  await p.locator(".skip").click();
  assert.equal(await p.locator("progress").getAttribute("value"), "138");
  // The television app is out whether or not the Mac one is.
  assert.equal(
    await p.locator('.actions .note a[href="https://play.google.com/store/apps/details?id=app.bitspring.video"]').count(),
    2,
  );
  assert.equal(
    await p.locator('#tv a[href="https://play.google.com/store/apps/details?id=app.bitspring.video"]').count(),
    1,
  );
  await p.locator("#tv .screen").scrollIntoViewIfNeeded();
  await p.locator("#tv .screen").evaluate((i) => i.decode());
  await p.locator("summary").first().press("Enter");
  assert.ok(
    await p
      .locator("details")
      .first()
      .evaluate((d) => d.open),
  );
  await p.evaluate(() => document.querySelector("#series").scrollIntoView({ behavior: "instant" }));
  await p.locator("select").selectOption(lang === "ru" ? "/" : "/ru/");
  await p.waitForURL(origin + (lang === "ru" ? "" : "ru/") + "#series");
  if (lang === "en") {
    await p.goto(origin);
    await p.waitForURL(origin + "ru/");
  }
  await p.close();
}
try {
  for (const engine of [chromium, webkit]) {
    const b = await engine.launch(engine === chromium && process.env.CHROME ? { channel: "chrome" } : {});
    try {
      for (const lang of ["en", "ru"]) {
        for (const [w, h] of widths) {
          console.log(engine.name(), lang, w);
          await check(b, lang, w, h);
        }
        const p = await b.newPage({ viewport: { width: 375, height: 812 } });
        for (const page of ["credits", "privacy", "support"]) {
          await p.goto(origin + (lang === "ru" ? "ru/" : "") + page + "/");
          await layout(p);
          assert.equal(await p.locator("article h1").count(), 1);
        }
        await p.close();
      }
      // Every other language: the layout at a phone and a laptop width, and its prose pages.
      for (const l of LOCALES.filter((l) => l.tag !== "en" && l.tag !== "ru")) {
        for (const [w, h] of [widths[0], widths[2]]) {
          console.log(engine.name(), l.tag, w);
          const p = await b.newPage({ viewport: { width: w, height: h } });
          p.on("pageerror", (e) => failures.push(l.tag + ": " + e));
          p.on("response", (r) => r.status() >= 400 && failures.push(r.url()));
          await p.goto(origin + l.path + "/");
          await layout(p);
          assert.equal(await p.locator("html").getAttribute("lang"), l.tag);
          assert.equal(await p.locator("html").getAttribute("dir"), l.dir ?? "ltr");
          if (l.dir === "rtl") {
            // The next tab sits to the left.
            await p.locator("#mode-tab-0").press("ArrowLeft");
            assert.ok(await p.locator("#mode-1").isVisible());
          }
          if (w === 375) {
            // On the smallest phones the first screen grows with its words, clear of the menu.
            await p.setViewportSize({ width: 320, height: 568 });
            const gap = await p.evaluate(
              () =>
                document.querySelector("h1").getBoundingClientRect().top +
                scrollY -
                document.querySelector(".nav").getBoundingClientRect().bottom,
            );
            assert.ok(gap > 0, l.tag + ": the heading is under the menu by " + -gap);
            await p.setViewportSize({ width: w, height: h });
            for (const page of ["credits", "privacy", "support"]) {
              await p.goto(origin + l.path + "/" + page + "/");
              await layout(p);
            }
          }
          await p.close();
        }
      }
    } finally {
      await b.close();
    }
  }
  assert.deepEqual(failures, []);
  console.log("OK");
} finally {
  await server.close();
}
