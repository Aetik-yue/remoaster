import React from "react";
import { Gamepad2, Keyboard, Radio, Settings, ShieldAlert, Unplug } from "lucide-react";
import logoPng from "../assets/logo.png";
import { SEAT_LABEL } from "../constants";
import { GuestStatusSnapshot, HostStatusSnapshot } from "../types";

export type TabMode = "host" | "guest" | "keymap" | "settings";

interface ConsoleRailProps {
  tab: TabMode;
  onSelectTab: (tab: TabMode) => void;
  hostStatus: HostStatusSnapshot | null;
  guestStatus: GuestStatusSnapshot | null;
  appVersion: string;
  hasUpdate: boolean;
  busy: boolean;
  onPanicRevoke: () => void;
  onDisconnectGuest: () => void;
}

/** Full-height left sidebar holding the flat gamepad brand mark, clean nav, and live session status. */
export const ConsoleRail: React.FC<ConsoleRailProps> = ({
  tab,
  onSelectTab,
  hostStatus,
  guestStatus,
  appVersion,
  hasUpdate,
  busy,
  onPanicRevoke,
  onDisconnectGuest,
}) => {
  const hostLive = Boolean(hostStatus?.running);
  const guestLive = Boolean(guestStatus?.connected);

  return (
    <aside className="sidebar" aria-label="主导航">
      <div className="sidebar-top">
        <div className="brand-header" data-tauri-drag-region>
          <img src={logoPng} alt="Remoaster" className="brand-logo" data-tauri-drag-region />
          <span className="brand-name" data-tauri-drag-region>
            Remoaster
          </span>
        </div>

        <nav className="sidebar-nav">
          <button
            type="button"
            className={`nav-item ${tab === "host" ? "active" : ""}`}
            onClick={() => onSelectTab("host")}
            title="我要当房主"
          >
            <span className="nav-item-icon">
              <Radio size={16} />
            </span>
            <span className="nav-item-label">我要当房主</span>
            {hostLive && <span className="status-dot accent" />}
          </button>

          <button
            type="button"
            className={`nav-item ${tab === "guest" ? "active" : ""}`}
            onClick={() => onSelectTab("guest")}
            title="加入房间"
          >
            <span className="nav-item-icon">
              <Gamepad2 size={16} />
            </span>
            <span className="nav-item-label">加入房间</span>
            {guestLive && <span className="status-dot" />}
          </button>

          <button
            type="button"
            className={`nav-item ${tab === "keymap" ? "active" : ""}`}
            onClick={() => onSelectTab("keymap")}
            title="按键映射"
          >
            <span className="nav-item-icon">
              <Keyboard size={16} />
            </span>
            <span className="nav-item-label">按键映射</span>
          </button>

          <button
            type="button"
            className={`nav-item ${tab === "settings" ? "active" : ""}`}
            onClick={() => onSelectTab("settings")}
            title={hasUpdate ? "设置（发现新版本可用）" : "设置"}
          >
            <span className="nav-item-icon">
              <Settings size={16} />
            </span>
            <span className="nav-item-label">设置</span>
            {hasUpdate && <span className="status-dot accent" />}
          </button>
        </nav>
      </div>

      <div className="sidebar-bottom">
        {hostLive && hostStatus ? (
          <div className="sidebar-session-card">
            <div className="sidebar-session-full">
              <div className="sidebar-session-head">
                <span className="row" style={{ gap: 6 }}>
                  <span className="status-dot accent" />
                  正在推流
                </span>
                <span className="mono">:{hostStatus.listen_v4_port}</span>
              </div>
              <div className="sidebar-session-room" title={hostStatus.room_name}>
                {hostStatus.room_name}
              </div>
              <div className="sidebar-session-meta">
                {hostStatus.fps.toFixed(1)} fps · {(hostStatus.current_bitrate_kbps / 1000).toFixed(1)} Mbps
              </div>
              <button
                type="button"
                className="btn btn-danger btn-sm"
                style={{ width: "100%", marginTop: 4 }}
                onClick={onPanicRevoke}
                title="紧急收回全部好友键鼠权限 (Ctrl+Alt+Shift+Backspace)"
              >
                <ShieldAlert size={13} /> 紧急收回键鼠
              </button>
            </div>

            <div className="sidebar-session-compact">
              <span className="status-dot accent" title={`推流中: ${hostStatus.room_name}`} />
              <button
                type="button"
                className="btn btn-danger btn-sm"
                onClick={onPanicRevoke}
                title="紧急收回全部好友键鼠权限"
                aria-label="紧急收回键鼠"
              >
                <ShieldAlert size={13} />
              </button>
            </div>
          </div>
        ) : guestLive && guestStatus ? (
          <div className="sidebar-session-card">
            <div className="sidebar-session-full">
              <div className="sidebar-session-head">
                <span className="row" style={{ gap: 6 }}>
                  <span className="status-dot" />
                  已连接
                </span>
                <span>{guestStatus.seat ? SEAT_LABEL[guestStatus.seat] : ""}</span>
              </div>
              <div className="sidebar-session-room" title={guestStatus.room_name}>
                {guestStatus.room_name}
              </div>
              <div className="sidebar-session-meta">
                {guestStatus.rtt_ms.toFixed(1)} ms · {guestStatus.fps.toFixed(0)} fps
              </div>
              <button
                type="button"
                className="btn btn-danger btn-sm"
                style={{ width: "100%", marginTop: 4 }}
                disabled={busy}
                onClick={onDisconnectGuest}
              >
                <Unplug size={13} /> {busy ? "断开中..." : "断开连接"}
              </button>
            </div>

            <div className="sidebar-session-compact">
              <span className="status-dot" title={`已连接: ${guestStatus.room_name}`} />
              <button
                type="button"
                className="btn btn-danger btn-sm"
                disabled={busy}
                onClick={onDisconnectGuest}
                title="断开连接"
                aria-label="断开连接"
              >
                <Unplug size={13} />
              </button>
            </div>
          </div>
        ) : (
          <div className="sidebar-footnote">
            智能直连 · 免驱动加速 · v{appVersion || "0.1.7"}
          </div>
        )}
      </div>
    </aside>
  );
};
