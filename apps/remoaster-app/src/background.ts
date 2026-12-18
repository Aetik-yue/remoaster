import type React from "react";
import { ResolvedTheme } from "./theme";

export type BackgroundMode = "default" | "preset" | "image";
export type BackgroundPresetId = "ember" | "cobalt" | "moss" | "graphite";
export type BackgroundFit = "cover" | "contain";

export interface BackgroundConfig {
  mode: BackgroundMode;
  presetId: BackgroundPresetId;
  blurPx: number;
  scrimOpacity: number;
  fit: BackgroundFit;
}

export interface BackgroundPreset {
  id: BackgroundPresetId;
  label: string;
  darkCss: string;
  lightCss: string;
}

export const DEFAULT_BACKGROUND_CONFIG: BackgroundConfig = {
  mode: "default",
  presetId: "ember",
  blurPx: 8,
  scrimOpacity: 72,
  fit: "cover",
};

export const BACKGROUND_PRESETS: BackgroundPreset[] = [
  {
    id: "ember",
    label: "落日余晖",
    darkCss:
      "radial-gradient(circle at 18% 20%, rgba(234, 90, 54, 0.32), transparent 55%), radial-gradient(circle at 84% 82%, rgba(245, 158, 11, 0.2), transparent 52%), #131417",
    lightCss:
      "radial-gradient(circle at 18% 20%, rgba(224, 78, 42, 0.24), transparent 55%), radial-gradient(circle at 84% 82%, rgba(245, 158, 11, 0.16), transparent 52%), #f6f4ef",
  },
  {
    id: "cobalt",
    label: "深海暮蓝",
    darkCss:
      "radial-gradient(circle at 20% 22%, rgba(56, 189, 248, 0.28), transparent 52%), radial-gradient(circle at 84% 82%, rgba(99, 102, 241, 0.24), transparent 52%), #11151d",
    lightCss:
      "radial-gradient(circle at 20% 22%, rgba(56, 189, 248, 0.22), transparent 52%), radial-gradient(circle at 84% 82%, rgba(99, 102, 241, 0.16), transparent 52%), #eff4f9",
  },
  {
    id: "moss",
    label: "林间松烟",
    darkCss:
      "radial-gradient(circle at 22% 20%, rgba(34, 197, 94, 0.24), transparent 54%), radial-gradient(circle at 82% 84%, rgba(20, 184, 166, 0.2), transparent 50%), #111714",
    lightCss:
      "radial-gradient(circle at 22% 20%, rgba(22, 163, 74, 0.2), transparent 54%), radial-gradient(circle at 82% 84%, rgba(20, 184, 166, 0.14), transparent 50%), #eff6f2",
  },
  {
    id: "graphite",
    label: "素雅微光",
    darkCss: "linear-gradient(135deg, #252832 0%, #141518 55%, #1d1b22 100%)",
    lightCss: "linear-gradient(135deg, #ffffff 0%, #e7e4dc 55%, #f2efe8 100%)",
  },
];

const CONFIG_STORAGE_KEY = "remoaster-background-config";
const IDB_NAME = "remoaster-assets";
const IDB_STORE = "backgrounds";
const IDB_KEY = "wallpaper";

/** Loads saved background preferences from localStorage with safe defaults. */
export function loadBackgroundConfig(): BackgroundConfig {
  try {
    const raw = localStorage.getItem(CONFIG_STORAGE_KEY);
    if (!raw) return DEFAULT_BACKGROUND_CONFIG;
    const parsed = JSON.parse(raw) as Partial<BackgroundConfig>;
    return {
      mode:
        parsed.mode === "default" || parsed.mode === "preset" || parsed.mode === "image"
          ? parsed.mode
          : "default",
      presetId: BACKGROUND_PRESETS.some((p) => p.id === parsed.presetId)
        ? (parsed.presetId as BackgroundPresetId)
        : "ember",
      blurPx:
        typeof parsed.blurPx === "number"
          ? Math.max(0, Math.min(24, Math.round(parsed.blurPx)))
          : 8,
      scrimOpacity:
        typeof parsed.scrimOpacity === "number"
          ? Math.max(20, Math.min(92, Math.round(parsed.scrimOpacity)))
          : 72,
      fit: parsed.fit === "contain" ? "contain" : "cover",
    };
  } catch {
    return DEFAULT_BACKGROUND_CONFIG;
  }
}

/** Saves background configuration to localStorage. */
export function saveBackgroundConfig(cfg: BackgroundConfig): void {
  try {
    localStorage.setItem(CONFIG_STORAGE_KEY, JSON.stringify(cfg));
  } catch {
    // Ignore storage restriction
  }
}

/** Resolves CSS background string for a built-in gradient preset under the active theme. */
export function getPresetCss(presetId: BackgroundPresetId, theme: ResolvedTheme): string {
  const preset = BACKGROUND_PRESETS.find((p) => p.id === presetId) ?? BACKGROUND_PRESETS[0];
  return theme === "dark" ? preset.darkCss : preset.lightCss;
}

/**
 * Computes consistent background media styling (gradient or custom image + blur overscan)
 * shared by both the app backdrop layer and the live Settings preview card.
 */
export function buildBackdropMediaStyle(
  config: BackgroundConfig,
  resolvedTheme: ResolvedTheme,
  customImageUrl: string | null
): React.CSSProperties | null {
  if (config.mode === "default") return null;
  if (config.mode === "image" && !customImageUrl) return null;

  const blurStyle: React.CSSProperties =
    config.blurPx > 0
      ? { filter: `blur(${config.blurPx}px)`, transform: "scale(1.06)" }
      : {};

  if (config.mode === "preset") {
    return {
      background: getPresetCss(config.presetId, resolvedTheme),
      ...blurStyle,
    };
  }

  return {
    backgroundImage: `url("${customImageUrl}")`,
    backgroundSize: config.fit,
    ...blurStyle,
  };
}

function openAssetsDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new Error("IndexedDB 不可用"));
      return;
    }
    const req = indexedDB.open(IDB_NAME, 1);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(IDB_STORE)) {
        db.createObjectStore(IDB_STORE);
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("无法打开背景存储"));
  });
}

/** Persists a user-selected background image Blob into IndexedDB without 5MB localStorage limits. */
export async function saveBackgroundImageBlob(blob: Blob): Promise<void> {
  const db = await openAssetsDb();
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(IDB_STORE, "readwrite");
    tx.objectStore(IDB_STORE).put(blob, IDB_KEY);
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("保存背景图片失败"));
  });
  db.close();
}

/** Loads any previously saved custom background image Blob from IndexedDB. */
export async function loadBackgroundImageBlob(): Promise<Blob | null> {
  try {
    const db = await openAssetsDb();
    const result = await new Promise<Blob | null>((resolve, reject) => {
      const tx = db.transaction(IDB_STORE, "readonly");
      const req = tx.objectStore(IDB_STORE).get(IDB_KEY);
      req.onsuccess = () => resolve((req.result as Blob | undefined) ?? null);
      req.onerror = () => reject(req.error ?? new Error("读取背景图片失败"));
    });
    db.close();
    return result;
  } catch {
    return null;
  }
}

/** Deletes the saved custom background image Blob from IndexedDB. */
export async function clearBackgroundImageBlob(): Promise<void> {
  try {
    const db = await openAssetsDb();
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(IDB_STORE, "readwrite");
      tx.objectStore(IDB_STORE).delete(IDB_KEY);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error("清除背景图片失败"));
    });
    db.close();
  } catch {
    // Ignore storage cleanup errors
  }
}
