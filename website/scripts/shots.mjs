// Gallery screenshots and share images from Codex's App Store set (BitSpring-Originals).
// Usage, from website/: node scripts/shots.mjs /path/to/BitSpring-Originals
import sharp from "sharp";
import { join } from "node:path";

const source = process.argv[2];
if (!source) throw new Error("Give the BitSpring-Originals folder.");
const out = "public/images/";
// The player's own languages; every other page shows the English window.
const languages = { en: "en-US", ru: "ru" };
const shots = { film: "02-Cinema", picture: "04-Picture", tracks: "03-Subtitles" };
for (const [lang, folder] of Object.entries(languages)) {
  for (const [key, file] of Object.entries(shots)) {
    for (const width of [800, 1600, 2560]) {
      await sharp(join(source, "Originals", folder, file + ".png"))
        .resize(width)
        .webp({ quality: 88 })
        .toFile(`${out}${key}-${lang}-${width}.webp`);
    }
  }
  await sharp(join(source, "Press", `BitSpring-Video-${folder}.png`))
    .resize(1200, 630)
    .jpeg({ quality: 86, mozjpeg: true })
    .toFile(`public/og-${lang}.jpg`);
}
