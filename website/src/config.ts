// Evaluated by Vite at build time. Keep preview builds out of search even after launch.
export const SITE_URL = (process.env.SITE_URL || "https://video.bitspring.app").replace(/\/$/, "");
export const INDEXABLE = process.env.INDEXABLE === "true" && process.env.VERCEL_ENV !== "preview";
export const LINKS = {
  github: "https://github.com/crash2bash/bitspring-video",
  music: "https://bitspring.app/",
  googlePlay: "https://play.google.com/store/apps/details?id=app.bitspring.video",
  macAppStore: process.env.MAC_APP_STORE_URL || "",
};
export const RELEASED = process.env.RELEASED === "true";
if (
  RELEASED &&
  !/^https:\/\/apps\.apple\.com\/(?:[a-z]{2}\/)?app\/(?:[^/?#]+\/)?id\d+(?:[?#].*)?$/.test(LINKS.macAppStore)
)
  throw new Error("RELEASED requires a confirmed Mac App Store URL for BitSpring Video.");
if (new URL(SITE_URL).origin !== SITE_URL || !SITE_URL.startsWith("https://"))
  throw new Error("Set SITE_URL to an HTTPS origin.");

// Only a public support mailbox belongs here. The value is rendered into static HTML.
export const SUPPORT_EMAIL = process.env.SUPPORT_EMAIL?.trim() || "";
if (SUPPORT_EMAIL && !/^[a-zA-Z0-9._+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$/.test(SUPPORT_EMAIL))
  throw new Error("Set SUPPORT_EMAIL to a single public email address.");
