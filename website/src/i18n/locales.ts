// The same languages, in the same order, as BitSpring for music (bitspring.app).
// The player itself speaks English and Russian; the site speaks all of these.
export interface Locale {
  tag: string;
  path: string;
  name: string;
  dir?: "rtl";
}
export const LOCALES: readonly Locale[] = [
  { tag: "en", path: "", name: "English" },
  { tag: "de", path: "de", name: "Deutsch" },
  { tag: "fr", path: "fr", name: "Français" },
  { tag: "es", path: "es", name: "Español" },
  { tag: "it", path: "it", name: "Italiano" },
  { tag: "pt-BR", path: "pt-br", name: "Português (Brasil)" },
  { tag: "nl", path: "nl", name: "Nederlands" },
  { tag: "sv", path: "sv", name: "Svenska" },
  { tag: "da", path: "da", name: "Dansk" },
  { tag: "nb", path: "nb", name: "Norsk bokmål" },
  { tag: "fi", path: "fi", name: "Suomi" },
  { tag: "pl", path: "pl", name: "Polski" },
  { tag: "cs", path: "cs", name: "Čeština" },
  { tag: "hu", path: "hu", name: "Magyar" },
  { tag: "ro", path: "ro", name: "Română" },
  { tag: "el", path: "el", name: "Ελληνικά" },
  { tag: "tr", path: "tr", name: "Türkçe" },
  { tag: "uk", path: "uk", name: "Українська" },
  { tag: "ru", path: "ru", name: "Русский" },
  { tag: "ar", path: "ar", name: "العربية", dir: "rtl" },
  { tag: "zh-Hans", path: "zh-hans", name: "简体中文" },
  { tag: "zh-Hant", path: "zh-hant", name: "繁體中文" },
  { tag: "ja", path: "ja", name: "日本語" },
  { tag: "ko", path: "ko", name: "한국어" },
];
export const DEFAULT_LOCALE = LOCALES[0];
export const localeUrl = (l: Locale) => (l.path ? `/${l.path}/` : "/");
