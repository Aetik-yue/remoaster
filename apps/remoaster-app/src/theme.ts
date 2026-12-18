import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauriRuntime } from "./constants";

export type ThemePreference = "system" | "dark" | "light";
export type ResolvedTheme = "dark" | "light";

const STORAGE_KEY = "remoaster-theme";
const CYCLE_ORDER: ThemePreference[] = ["system", "dark", "light"];

/** Reads persisted theme preference, defaulting to following the OS theme. */
export function loadThemePreference(): ThemePreference {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === "system" || raw === "dark" || raw === "light") {
      return raw;
    }
  } catch {
    // Ignore storage restriction
  }
  return "system";
}

/** Persists the selected theme preference to localStorage. */
export function saveThemePreference(pref: ThemePreference): void {
  try {
    localStorage.setItem(STORAGE_KEY, pref);
  } catch {
    // Ignore storage restriction
  }
}

/** Cycles through system -> dark -> light theme preferences. */
export function nextThemePreference(current: ThemePreference): ThemePreference {
  const idx = CYCLE_ORDER.indexOf(current);
  return CYCLE_ORDER[(idx + 1) % CYCLE_ORDER.length];
}

/** Resolves a theme preference to the concrete dark or light palette. */
export function resolveTheme(pref: ThemePreference): ResolvedTheme {
  if (pref === "dark" || pref === "light") return pref;
  if (typeof window !== "undefined" && window.matchMedia) {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "dark";
}

/** Applies the resolved theme to DOM attributes and Tauri native window theme. */
export function applyTheme(pref: ThemePreference): ResolvedTheme {
  const resolved = resolveTheme(pref);
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.style.colorScheme = resolved;
  }
  if (isTauriRuntime()) {
    const nativeTheme = pref === "system" ? null : pref;
    void getCurrentWindow()
      .setTheme(nativeTheme)
      .catch(() => {});
  }
  return resolved;
}
