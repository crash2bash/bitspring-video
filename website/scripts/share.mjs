// The picture messengers and social networks show next to a link to the site (1200 × 630): the
// player's name and its two real screens, the Mac window and the television, from public/images.
// The line under the name is the page's own title, so the two cannot drift apart.
// Usage, from website/, with Google Chrome installed: node scripts/share.mjs
import { readFileSync } from "node:fs";
import { chromium } from "playwright";
import sharp from "sharp";

const uri = (path, type) => `data:${type};base64,${readFileSync(path).toString("base64")}`;
const picture = (name) => uri(`public/images/${name}.webp`, "image/webp");
const face = (script, range) => `@font-face {
  font-family: Flex; font-weight: 100 1000; font-stretch: 25% 151%; unicode-range: ${range};
  src: url(${uri(`node_modules/@fontsource-variable/roboto-flex/files/roboto-flex-${script}-full-normal.woff2`, "font/woff2")});
}`;
const css = `${face("latin", "U+0000-00FF, U+2000-206F")} ${face("cyrillic", "U+0400-045F")}
* { box-sizing: border-box; margin: 0; }
body { position: relative; width: 1200px; height: 630px; overflow: hidden; background: #000; color: #fff; font-family: Flex; }
h1, p, img { position: absolute; white-space: nowrap; }
h1 { left: 46px; top: 24px; font-size: 146px; line-height: 1; font-weight: 450; font-stretch: 151%; letter-spacing: -0.035em; }
p { left: 58px; top: 184px; font-size: 42px; line-height: 1.2; font-weight: 450; }
.mac { left: 58px; top: 303px; width: 469px; height: 293px; }
.tv { left: 549px; top: 256px; width: 595px; height: 340px; }
.mac.screen { border-radius: 10px; box-shadow: 0 0 0 1px rgb(255 255 255 / 0.22); }
.tv.screen { border: 6px solid #050505; border-radius: 8px; box-shadow: 0 0 0 1px rgb(255 255 255 / 0.28); }
.glow { filter: blur(60px) saturate(1.5) brightness(1.4); opacity: 0.6; }`;

const browser = await chromium.launch({ channel: "chrome", headless: true });
// Drawn at twice the size and reduced: the small text in the two windows comes out cleaner.
const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, deviceScaleFactor: 2 });
for (const lang of ["en", "ru"]) {
  const { title } = JSON.parse(readFileSync(`src/i18n/locales/${lang}.json`, "utf8"));
  const [name, line] = title.split(" — ");
  const mac = picture(`film-${lang}-2560`);
  await page.setContent(`<style>${css}</style>
    <img class="mac glow" src="${mac}"><img class="tv glow" src="${picture("tv-glow")}">
    <img class="mac screen" src="${mac}"><img class="tv screen" src="${picture(`tv-${lang}-1920`)}">
    <h1>${name}</h1><p>${line[0].toUpperCase() + line.slice(1)}</p>`);
  const right = await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all([...document.images].map((image) => image.decode()));
    return Math.max(...[...document.querySelectorAll("h1, p")].map((e) => e.getBoundingClientRect().right));
  });
  if (right > 1150) throw new Error(`${lang}: the words run past the margin (${Math.round(right)} px).`);
  await sharp(await page.screenshot())
    .resize(1200, 630)
    .jpeg({ quality: 88, mozjpeg: true, chromaSubsampling: "4:4:4" })
    .toFile(`public/share-${lang}.jpg`);
}
await browser.close();
