export const LOCALES = [
  { tag: "en", path: "", name: "English" },
  { tag: "ru", path: "ru", name: "Русский" },
];
export type Locale = (typeof LOCALES)[number];
export const DEFAULT_LOCALE = LOCALES[0];
export const localeUrl = (l: Locale) => (l.path ? `/${l.path}/` : "/");
