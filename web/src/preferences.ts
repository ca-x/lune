import { useSyncExternalStore } from "react";
import { syncLazyCatMobile } from "./lazycatMobile";
export type Lang = "zh" | "en";
export type ThemeMode = "light" | "dark" | "system";
export type Palette = "moon" | "tide" | "amber";
type Settings = {
  language: Lang;
  theme: ThemeMode;
  palette: Palette;
};
const listeners = new Set<() => void>();
const temporary: Partial<Settings> = {};
function get(key: keyof Settings) {
  try {
    return temporary[key] ?? localStorage.getItem(`lune.${key}`);
  } catch {
    return temporary[key];
  }
}
const systemTheme = window.matchMedia("(prefers-color-scheme: dark)");
export function currentLang(): Lang {
  const value = get("language");
  if (value === "en" || value === "zh") return value;
  for (const locale of navigator.languages || [navigator.language]) {
    const language = locale.toLowerCase().split("-")[0];
    if (language === "en" || language === "zh") return language;
  }
  return "en";
}
function currentMode(): ThemeMode {
  const value = get("theme");
  return value === "light" || value === "dark" ? value : "system";
}
function currentPalette(): Palette {
  const value = get("palette");
  return value === "tide" || value === "amber" ? value : "moon";
}
const connection = (navigator as Navigator & {
  connection?: EventTarget & { saveData?: boolean; effectiveType?: string };
}).connection;
function updateDataPreference() {
  const slow = connection?.effectiveType;
  document.documentElement.toggleAttribute(
    "data-save-data",
    !!connection?.saveData || slow === "2g" || slow === "slow-2g",
  );
}
connection?.addEventListener?.("change", updateDataPreference);
updateDataPreference();
function update() {
  const root = document.documentElement,
    mode = currentMode();
  root.lang = currentLang() === "zh" ? "zh-CN" : "en";
  root.dataset.theme =
    mode === "system" ? (systemTheme.matches ? "dark" : "light") : mode;
  root.dataset.palette = currentPalette();
  const surface = getComputedStyle(root).getPropertyValue("--bg").trim();
  if (surface)
    document
      .querySelectorAll('meta[name="theme-color"]')
      .forEach((m) => m.setAttribute("content", surface));
  syncLazyCatMobile(surface);
  listeners.forEach((fn) => fn());
}
function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}
systemTheme.addEventListener("change", update);
window.addEventListener("storage", update);
window.addEventListener("languagechange", update);
update();
export function useLang() {
  return useSyncExternalStore(subscribe, currentLang);
}
export function useMode() {
  return useSyncExternalStore(subscribe, currentMode);
}
export function usePalette() {
  return useSyncExternalStore(subscribe, currentPalette);
}
export function useText() {
  const lang = useLang();
  return (zh: string, en: string) => (lang === "zh" ? zh : en);
}
export function text(zh: string, en: string) {
  return currentLang() === "zh" ? zh : en;
}
export function setPreference<K extends keyof Settings>(
  setting: K,
  value: Settings[K],
) {
  try {
    localStorage.setItem(`lune.${setting}`, value);
    delete temporary[setting];
  } catch {
    Object.assign(temporary, { [setting]: value });
  }
  update();
}
