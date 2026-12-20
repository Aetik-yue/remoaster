import React, { useMemo, useState } from "react";
import {
  AlertTriangle,
  Check,
  ClipboardCopy,
  Keyboard,
  Mouse,
  RefreshCw,
  Unplug,
} from "lucide-react";
import { NAT_LABEL, PATH_LABEL, SEAT_COLOR, SEAT_LABEL } from "../constants";
import {
  ConnectProgressEvent,
  EnvironmentDiagnostics,
  GuestStatusSnapshot,
  LanRoomInfo,
  RelayStatusSnapshot,
  StunJoinPrepResult,
} from "../types";
import { HardwareSelect, HardwareSelectOption, PinInput, SegmentedDeck } from "./HardwareControls";

interface GuestViewProps {
  diag: EnvironmentDiagnostics | null;
  busy: boolean;
  guestStatus: GuestStatusSnapshot | null;
  relayStatus: RelayStatusSnapshot | null;
  connectProgress: ConnectProgressEvent | null;

  guestNickname: string;
  setGuestNickname: (v: string) => void;
  guestPin: string;
  setGuestPin: (v: string) => void;
  useKeyboardGamepad: boolean;
  setUseKeyboardGamepad: (v: boolean) => void;
  selectedXInput: number | null;
  setSelectedXInput: (v: number | null) => void;

  lanRooms: LanRoomInfo[];
  scanningLan: boolean;
  directAddr: string;
  setDirectAddr: (v: string) => void;

  hostTokenInput: string;
  setHostTokenInput: (v: string) => void;
  stunPrep: StunJoinPrepResult | null;

  onScanLan: () => void;
  onJoinDirect: (targetAddr?: string) => void;
  onJoinSmart: (rawInvite?: string) => void;
  onPrepareStun: () => void;
  onConnectStun: () => void;
  onDisconnect: () => void;
  onToggleKeyboardGamepad: (next: boolean) => void;
  onTogglePointerLock: (next: boolean) => void;
  onCopyText: (text: string, label: string) => void;
  onOpenKeymap: () => void;
}

/** Guest connection workbench supporting LAN discovery, direct IP, STUN punch, and live telemetry. */
export const GuestView: React.FC<GuestViewProps> = ({
  diag,
  busy,
  guestStatus,
  relayStatus,
  connectProgress,
  guestNickname,
  setGuestNickname,
  guestPin,
  setGuestPin,
  useKeyboardGamepad,
  setUseKeyboardGamepad,
  selectedXInput,
  setSelectedXInput,
  lanRooms,
  scanningLan,
  directAddr,
  setDirectAddr,
  hostTokenInput,
  setHostTokenInput,
  stunPrep,
  onScanLan,
  onJoinDirect,
  onJoinSmart,
  onPrepareStun,
  onConnectStun,
  onDisconnect,
  onToggleKeyboardGamepad,
  onTogglePointerLock,
  onCopyText,
  onOpenKeymap,
}) => {
  const [copiedAnswer, setCopiedAnswer] = useState(false);

  const xinputOptions: Array<HardwareSelectOption<number>> = useMemo(
    () =>
      (diag?.xinput_indices ?? []).map((idx) => ({
        value: idx,
        label: `本地 XInput 手柄 #${idx + 1}`,
        meta: `通道 ${idx}`,
      })),
    [diag]
  );

  const handleCopyAnswer = (token: string) => {
    onCopyText(token, "RM1:G: 回执码");
    setCopiedAnswer(true);
    window.setTimeout(() => setCopiedAnswer(false), 1600);
  };

  if (guestStatus?.connected) {
    const seatColor = guestStatus.seat ? SEAT_COLOR[guestStatus.seat] : "var(--green)";
    return (
      <div className="workspace-scroll">
        <div className="live-stack">
          <div className="room-bar">
            <div className="room-bar-left">
              <span className="status-dot" />
              <span className="room-bar-title">{guestStatus.room_name}</span>
              <span className="seat-pill" style={{ background: seatColor }}>
                {guestStatus.seat ? `座位 ${SEAT_LABEL[guestStatus.seat]}` : "分配中"}
              </span>
              {guestStatus.path_kind && (
                <span className="chip">{PATH_LABEL[guestStatus.path_kind]}</span>
              )}
            </div>

            <button
              type="button"
              className="btn btn-danger"
              disabled={busy}
              onClick={onDisconnect}
            >
              <Unplug size={14} /> {busy ? "断开中..." : "断开联机"}
            </button>
          </div>

          {guestStatus.path_kind === "Relay" && (
            <div className="alert-strip">
              <span className="alert-strip-msg">
                当前网络限制较严，已通过内置备用加速通道连接（自动开启流畅省流模式，无需安装任何软件）。
              </span>
            </div>
          )}

          <div className="telemetry-strip">
            <div className="telemetry-cell">
              <span className="telemetry-label">延迟 / 抖动</span>
              <span className="telemetry-val">
                {guestStatus.rtt_ms.toFixed(1)} ms
              </span>
              <span className="telemetry-sub mono">抖动 {guestStatus.jitter_ms.toFixed(1)} ms</span>
            </div>

            <div className="telemetry-cell">
              <span className="telemetry-label">丢包率 / 帧率</span>
              <span className="telemetry-val">{guestStatus.fps.toFixed(0)} fps</span>
              <span className="telemetry-sub mono">丢包 {guestStatus.loss_pct.toFixed(1)}%</span>
            </div>

            <div className="telemetry-cell">
              <span className="telemetry-label">硬解耗时 / 房主编码</span>
              <span className="telemetry-val">{guestStatus.decode_ms.toFixed(1)} ms</span>
              <span className="telemetry-sub mono">{guestStatus.encoder_backend || "-"}</span>
            </div>

            <div className="telemetry-cell">
              <span className="telemetry-label">远端输入权限</span>
              <div className="row" style={{ marginTop: 4 }}>
                <span className="chip green">手柄开</span>
                <span className={`chip ${guestStatus.allow_keyboard ? "green" : ""}`}>
                  键盘{guestStatus.allow_keyboard ? "开" : "关"}
                </span>
                <span className={`chip ${guestStatus.allow_mouse ? "green" : ""}`}>
                  鼠标{guestStatus.allow_mouse ? "开" : "关"}
                </span>
              </div>
            </div>
          </div>

          <section className="surface-box">
            <div className="surface-head">
              <span className="surface-title">本地操控与播放窗口</span>
              <button type="button" className="btn btn-sm" onClick={onOpenKeymap}>
                <Keyboard size={13} /> 调整按键映射
              </button>
            </div>

            <div className="row">
              <button
                type="button"
                className={`btn ${guestStatus.keyboard_gamepad_enabled ? "btn-active" : ""}`}
                onClick={() => onToggleKeyboardGamepad(!guestStatus.keyboard_gamepad_enabled)}
              >
                <Keyboard size={14} />
                {guestStatus.keyboard_gamepad_enabled ? "键盘模拟手柄: 开启" : "键盘模拟手柄: 关闭"}
              </button>

              <button
                type="button"
                className={`btn ${guestStatus.pointer_locked ? "btn-active" : ""}`}
                disabled={!guestStatus.allow_mouse}
                onClick={() => onTogglePointerLock(!guestStatus.pointer_locked)}
                title={
                  guestStatus.allow_mouse
                    ? "开启或释放 3D 视角相对鼠标锁定"
                    : "房主尚未开放鼠标权限"
                }
              >
                <Mouse size={14} />
                {guestStatus.pointer_locked ? "取消 3D 相对鼠标锁定" : "开启 3D 相对鼠标锁定"}
              </button>
            </div>

            <div className="hotkey-bar">
              <span className="hotkey-item">
                <span className="kbd">F11</span> 全屏切换
              </span>
              <span className="hotkey-item">
                <span className="kbd">Ctrl+Shift+O</span> 显隐诊断 HUD
              </span>
              <span className="hotkey-item">
                <span className="kbd">Ctrl+Alt</span> 释放鼠标锁定
              </span>
            </div>
          </section>
        </div>
      </div>
    );
  }

  return (
    <div className="workspace-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">加入好友房间</h1>
          <div className="page-sub">支持局域网自动发现、IP 直连与跨网 STUN 口令打洞</div>
        </div>
      </div>

      <div className="workbench-split">
        <section className="workbench-col">
          <h2 className="section-heading">身份、外设与直连</h2>

          <div className="two-col-inline">
            <div className="field">
              <label className="field-label">我的昵称</label>
              <input
                type="text"
                className="hw-input"
                value={guestNickname}
                onChange={(e) => setGuestNickname(e.target.value)}
                placeholder="输入玩家昵称"
              />
            </div>

            <div className="field">
              <div className="field-label-row">
                <label className="field-label">房间密码</label>
                <span className="field-hint">无密留空</span>
              </div>
              <PinInput
                value={guestPin}
                onChange={setGuestPin}
                placeholder="4 位密码"
                ariaLabel="房间 PIN"
              />
            </div>
          </div>

          <div className="field">
            <span className="field-label">手柄控制方式</span>
            <SegmentedDeck
              value={useKeyboardGamepad ? "keyboard" : "xinput"}
              onChange={(mode) => setUseKeyboardGamepad(mode === "keyboard")}
              options={[
                { value: "xinput", label: "物理手柄 (XInput)" },
                { value: "keyboard", label: "键盘模拟 Xbox 手柄" },
              ]}
            />
          </div>

          {!useKeyboardGamepad ? (
            <div className="field">
              <label className="field-label">本地手柄槽位</label>
              <HardwareSelect
                value={selectedXInput}
                options={xinputOptions}
                onChange={(val) => setSelectedXInput(val)}
                placeholder="选择本地手柄"
                emptyText="未检测到物理手柄（可切换上方键盘模拟）"
                ariaLabel="选择本地 XInput 手柄槽位"
              />
            </div>
          ) : (
            <div className="row" style={{ justifyContent: "space-between" }}>
              <span className="field-hint">播放窗获焦时接管键盘映射输入</span>
              <button type="button" className="btn btn-sm" onClick={onOpenKeymap}>
                调整键位映射
              </button>
            </div>
          )}

          <div className="divider-h" />

          <div className="surface-head">
            <h3 className="section-heading">局域网与 IP 直连</h3>
            <button
              type="button"
              className="btn btn-sm"
              disabled={scanningLan}
              onClick={onScanLan}
            >
              <RefreshCw size={12} className={scanningLan ? "spin-slow" : undefined} />
              {scanningLan ? "扫描中..." : "扫描局域网"}
            </button>
          </div>

          {lanRooms.length > 0 ? (
            <div className="lan-list">
              {lanRooms.map((r, i) => (
                <button
                  key={i}
                  type="button"
                  className="lan-room-btn"
                  onClick={() => {
                    setDirectAddr(r.addr);
                    onJoinDirect(r.addr);
                  }}
                >
                  <div className="lan-room-meta">
                    <span className="lan-room-title">{r.room_name}</span>
                    <span className="lan-room-host">房主：{r.host_name}</span>
                  </div>
                  <div className="lan-room-right">
                    <span className="chip green">同局域网 · 点击加入</span>
                    <span className="chip">
                      {r.occupied_seats}/{r.max_seats} 人
                    </span>
                    {r.requires_pin && <span className="chip amber">需密码</span>}
                    <span className="chip mono">{r.addr}</span>
                  </div>
                </button>
              ))}
            </div>
          ) : (
            <div className="field-hint">
              {scanningLan
                ? "正在广播探测同局域网房主..."
                : "点击「扫描局域网」查找房间，或直接输入地址加入"}
            </div>
          )}

          <div className="row-nowrap">
            <input
              type="text"
              className="hw-input mono flex-1"
              placeholder="粘贴房主「推荐」局域网地址，如 192.168.1.50:47891"
              value={directAddr}
              onChange={(e) => setDirectAddr(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && directAddr.trim() && !busy) {
                  onJoinDirect();
                }
              }}
            />
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy || !directAddr.trim()}
              onClick={() => onJoinDirect()}
            >
              直连加入
            </button>
          </div>
          <span className="field-hint" style={{ lineHeight: 1.55 }}>
            仅适合同路由器/同宿舍直连，请向房主索要带「推荐」标签的地址（不要填虚拟机网卡）；异地联机请直接使用右侧「粘贴房间口令一键加入」。
          </span>
        </section>

        <section className="workbench-col with-divider">
          <h2 className="section-heading">粘贴房间口令一键加入</h2>

          <div className="field">
            <label className="field-label">粘贴房主发来的房间口令（RM1:H:...）</label>
            <textarea
              className="hw-textarea mono"
              rows={3}
              placeholder="RM1:H:..."
              value={hostTokenInput}
              onChange={(e) => setHostTokenInput(e.target.value)}
            />
          </div>

          <div>
            <button
              type="button"
              className="btn btn-primary btn-lg"
              style={{ width: "100%" }}
              disabled={busy || !hostTokenInput.trim()}
              onClick={() => onJoinSmart()}
            >
              {busy ? "正在智能连接…" : "一键加入房间"}
            </button>
          </div>

          {busy && connectProgress && (
            <div className="alert-strip">
              <span className="alert-strip-msg">
                <RefreshCw size={14} className="spin-slow" />
                {connectProgress.message}
              </span>
            </div>
          )}

          <div className="field-hint" style={{ lineHeight: 1.65 }}>
            {relayStatus?.enabled && relayStatus?.available
              ? "优先尝试最快直连；若遇到手机热点或跨省网络限制，会自动切换内置免驱动备用通道，无需下载安装任何穿透软件。"
              : "当前备用加速通道未启用或缺少组件；可在左侧「设置」中开启后免口令直连热点。"}
          </div>

          <details className="advanced-fold">
            <summary>高级：纯 P2P 回执码打洞（不经过中继）</summary>
            <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 10 }}>
              <div>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={busy || !hostTokenInput.trim()}
                  onClick={onPrepareStun}
                >
                  解析并生成 RM1:G 回执码
                </button>
              </div>

              {stunPrep ? (
                <div className="surface-box">
                  <div className="row">
                    <span className="chip">房主：{NAT_LABEL[stunPrep.host_nat_type]}</span>
                    <span className="chip">本机：{NAT_LABEL[stunPrep.guest_nat_type]}</span>
                  </div>

                  {stunPrep.both_symmetric_warning ? (
                    <div className="alert-strip warn">
                      <span className="alert-strip-msg">
                        <AlertTriangle size={14} />
                        检测到双方网络限制较严（双对称型 NAT 且无可用 IPv6），纯直连大概率超时，建议直接点击上方「一键加入房间」自动走内置备用通道。
                      </span>
                    </div>
                  ) : (stunPrep.host_nat_type === "Symmetric" ||
                      stunPrep.guest_nat_type === "Symmetric") && (
                    <div className="alert-strip">
                      <span className="alert-strip-msg">
                        <AlertTriangle size={14} />
                        检测到一方网络限制较严；若纯直连超时，直接点击上方「一键加入房间」即可自动走备用通道。
                      </span>
                    </div>
                  )}

                  <div className="field">
                    <label className="field-label">第二步：把回执码发给房主导入，然后发起连接</label>
                    <input
                      type="text"
                      className="hw-input mono"
                      readOnly
                      value={stunPrep.answer_token}
                      onClick={(e) => e.currentTarget.select()}
                    />
                  </div>

                  <div className="row">
                    <button
                      type="button"
                      className="btn"
                      onClick={() => handleCopyAnswer(stunPrep.answer_token)}
                    >
                      {copiedAnswer ? (
                        <Check size={13} color="var(--green)" />
                      ) : (
                        <ClipboardCopy size={13} />
                      )}
                      {copiedAnswer ? "已复制回执码" : "复制回执码"}
                    </button>

                    <button
                      type="button"
                      className="btn btn-active flex-1"
                      disabled={busy}
                      onClick={onConnectStun}
                    >
                      房主已导入，开始打洞连接
                    </button>
                  </div>
                </div>
              ) : (
                <div className="field-hint" style={{ lineHeight: 1.6 }}>
                  仅适合不想经过中继节点、且双方网络允许 UDP 打洞的进阶玩家。普通用户请直接点击上方「一键加入房间」。
                </div>
              )}
            </div>
          </details>
        </section>
      </div>
    </div>
  );
};
