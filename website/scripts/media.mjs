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
const shots = {
  film: join(source, "out/1-film.png"),
  picture: join(source, "out/3-settings.png"),
  tracks: process.argv[3],
};
for (const [key, path] of Object.entries(shots)) {
  if (!path) continue;
  for (const width of [800, 1600, 2560]) {
    await sharp(path)
      .resize(width)
      .webp({ quality: 88 })
      .toFile(out + key + "-" + width + ".webp");
  }
}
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
