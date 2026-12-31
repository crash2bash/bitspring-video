import sharp from "sharp";
import { join } from "node:path";

const source = process.argv[2] || "/Volumes/Dev/bsv-store-shots";
const out = "public/images/";
for (let i = 1; i <= 5; i++) {
  for (const width of [960, 1920]) {
    await sharp(join(source, "frames", "shot" + i + ".png"))
      .resize(width)
      .webp({ quality: 86 })
      .toFile(out + "frame" + i + "-" + width + ".webp");
  }
}
// Gallery screenshots come from scripts/shots.mjs, the share pictures from scripts/share.mjs.
for (const [name, size] of [
  ["favicon", 64],
  ["apple-touch-icon", 180],
]) {
  await sharp("../assets/icon/icon.png")
    .extract({ left: 100, top: 100, width: 824, height: 824 })
    .resize(size)
    .png()
    .toFile("public/" + name + ".png");
}
