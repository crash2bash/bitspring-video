// The Android TV home screen (1920 × 1080, one per language the player speaks) and the light it
// throws on the wall. Usage, from website/: node scripts/tv.mjs /path/to/play-art/screens
import sharp from "sharp";
import { join } from "node:path";

const source = process.argv[2];
if (!source) throw new Error("Give the folder with en/ and ru/ television screenshots.");
const out = "public/images/";
for (const lang of ["en", "ru"]) {
  for (const width of [960, 1920]) {
    await sharp(join(source, lang, "02-home.png"))
      .resize(width)
      .webp({ quality: 88 })
      .toFile(`${out}tv-${lang}-${width}.webp`);
  }
}
// The page blurs this one, so a few pixels are enough, and both languages share it.
await sharp(join(source, "en", "02-home.png")).resize(64).webp({ quality: 80 }).toFile(out + "tv-glow.webp");
