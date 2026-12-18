import React, { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { AlertTriangle, Check, Copy, Minus, Monitor, Moon, RefreshCw, Square, Sun, X } from "lucide-react";
import { isTauriRuntime } from "../constants";
import { ThemePreference } from "../theme";
import { EnvironmentDiagnostics } from "../types";

interface TitleBarProps {
  diag: EnvironmentDiagnostics | null;
  refreshing: boolean;
  onRefresh: () => void;
  onToggleVigemGuide: () => void;
  themePref: ThemePreference;
  onCycleTheme: () => void;
  isMaximized: boolean;
  onMaximizedChange: (maximized: boolean) => void;
}

const THEME_META: Record<ThemePreference, { label: string; title: string }> = {
  system: { label: "自动", title: "外观：跟随系统（点击切换为夜间模式）" },
  dark: { label: "夜间", title: "外观：夜间模式（点击切换为白天模式）" },
  light: { label: "白天", title: "外观：白天模式（点击切换为跟随系统）" },
};

/** Slim frameless window bar integrating drag region, status, theme switcher, and window controls. */
export const TitleBar: React.FC<TitleBarProps> = ({
  diag,
  refreshing,
  onRefresh,
  onToggleVigemGuide,
  themePref,
  onCycleTheme,
  isMaximized,
  onMaximizedChange,
}) => {
  const [canWindowControl, setCanWindowControl] = useState(false);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    setCanWindowControl(true);
    let unlisten: (() => void) | undefined;
    const win = getCurrentWindow();
    void win
      .isMaximized()
      .then((m) => onMaximizedChange(m))
      .catch(() => {});

    void win
      .onResized(async () => {
        try {
          onMaximizedChange(await win.isMaximized());
        } catch {
          // Ignore outside Tauri
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});

    return () => {
      if (unlisten) unlisten();
    };
  }, [onMaximizedChange]);

  const handleMinimize = () => {
    if (!canWindowControl) return;
    void getCurrentWindow().minimize();
  };

  const handleToggleMaximize = () => {
    if (!canWindowControl) return;
    void getCurrentWindow().toggleMaximize();
  };

  const handleClose = () => {
    if (!canWindowControl) return;
    void getCurrentWindow().close();
  };

  const encoderLabel = diag?.encoder
    ? `${diag.encoder.name}${diag.encoder.mode === "D3D11ZeroCopyHw" ? " · 零拷贝" : ""}`
    : diag?.encoder_error
    ? "编码器异常"
    : "正在探测显卡...";

  const themeInfo = THEME_META[themePref];

  return (
    <header className="windowbar">
      <div className="windowbar-drag" data-tauri-drag-region />

      <div className="windowbar-status">
        {diag &&
          (diag.vigem.installed ? (
            <span className="sys-status-text" title={diag.vigem.message}>
              <Check size={12} color="var(--green)" />
              ViGEm 就绪
            </span>
          ) : (
            <button
              type="button"
              className="sys-warn-btn"
              onClick={onToggleVigemGuide}
              title={diag.vigem.message}
            >
              <AlertTriangle size={12} />
              缺少 ViGEmBus
            </button>
          ))}

        {diag && <span className="sys-sep">·</span>}

        <span className="sys-status-text" title={diag?.encoder?.mode ?? ""}>
          {encoderLabel}
        </span>

        <button
          type="button"
          className="icon-btn"
          onClick={onRefresh}
          title="刷新显示器、窗口与驱动状态"
          aria-label="刷新设备状态"
        >
          <RefreshCw size={13} className={refreshing ? "spin-slow" : undefined} />
        </button>

        <button
          type="button"
          className="theme-btn"
          onClick={onCycleTheme}
          title={themeInfo.title}
          aria-label={themeInfo.title}
        >
          {themePref === "dark" ? (
            <Moon size={12} />
          ) : themePref === "light" ? (
            <Sun size={12} />
          ) : (
            <Monitor size={12} />
          )}
          <span>{themeInfo.label}</span>
        </button>
      </div>

      <div className="win-controls" role="group" aria-label="窗口控制">
        <button
          type="button"
          className="win-btn"
          onClick={handleMinimize}
          aria-label="最小化窗口"
          title="最小化"
        >
          <Minus size={14} />
        </button>
        <button
          type="button"
          className="win-btn"
          onClick={handleToggleMaximize}
          aria-label={isMaximized ? "还原窗口" : "最大化窗口"}
          title={isMaximized ? "还原" : "最大化"}
        >
          {isMaximized ? <Copy size={12} /> : <Square size={11} />}
        </button>
        <button
          type="button"
          className="win-btn close"
          onClick={handleClose}
          aria-label="关闭窗口"
          title="关闭"
        >
          <X size={14} />
        </button>
      </div>
    </header>
  );
};
