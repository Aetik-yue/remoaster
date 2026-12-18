import React, { useMemo, useState } from "react";
import {
  Check,
  ClipboardCopy,
  Keyboard,
  Mouse,
  Play,
  Power,
  ShieldAlert,
  Volume2,
  VolumeX,
} from "lucide-react";
import { NAT_LABEL, PATH_LABEL, QUALITY_PRESETS, SEAT_COLOR, SEAT_LABEL, SEAT_OPTIONS } from "../constants";
import { EnvironmentDiagnostics, HostStatusSnapshot, QualityPreset, SeatId } from "../types";
import {
  HardwareSelect,
  HardwareSelectOption,
  PinInput,
  PrecisionSlider,
  RockerSwitch,
  SegmentedDeck,
} from "./HardwareControls";

interface HostViewProps {
  diag: EnvironmentDiagnostics | null;
  busy: boolean;
  hostStatus: HostStatusSnapshot | null;

  roomName: string;
  setRoomName: (v: string) => void;
  hostPin: string;
  setHostPin: (v: string) => void;
  captureKind: "monitor" | "window";
  setCaptureKind: (v: "monitor" | "window") => void;
  selectedMonitor: number;
  setSelectedMonitor: (v: number) => void;
  selectedWindowHwnd: number;
  setSelectedWindowHwnd: (hwnd: number) => void;
  audioKind: "process" | "system" | "disabled";
  setAudioKind: (v: "process" | "system" | "disabled") => void;
  selectedAudioPid: number;
  setSelectedAudioPid: (pid: number) => void;
  quality: QualityPreset;
  onSelectQuality: (q: QualityPreset) => void;
  bitrateKbps: number;
  setBitrateKbps: (v: number) => void;
  hostOccupiesP1: boolean;
  setHostOccupiesP1: (v: boolean) => void;
  enableFec: boolean;
  setEnableFec: (v: boolean) => void;
  enableAimd: boolean;
  setEnableAimd: (v: boolean) => void;

  answerInput: string;
  setAnswerInput: (v: string) => void;

  onStartHost: () => void;
  onStopHost: () => void;
  onCreateInvite: () => void;
  onAcceptAnswer: () => void;
  onCopyText: (text: string, label: string) => void;
  onSetAudioMuted: (muted: boolean) => void;
  onPanicRevoke: () => void;
  onSwitchAudioSystem: () => void;
  onSetHostP1: (occupies: boolean) => void;
  onSetPermissions: (sessionId: number, allowKeyboard: boolean, allowMouse: boolean) => void;
  onReassignSeat: (sessionId: number, seat: SeatId) => void;
  onKickGuest: (sessionId: number) => void;
}

/** Host room configuration workbench and live multi-seat session manager. */
export const HostView: React.FC<HostViewProps> = ({
  diag,
  busy,
  hostStatus,
  roomName,
  setRoomName,
  hostPin,
  setHostPin,
  captureKind,
  setCaptureKind,
  selectedMonitor,
  setSelectedMonitor,
  selectedWindowHwnd,
  setSelectedWindowHwnd,
  audioKind,
  setAudioKind,
  selectedAudioPid,
  setSelectedAudioPid,
  quality,
  onSelectQuality,
  bitrateKbps,
  setBitrateKbps,
  hostOccupiesP1,
  setHostOccupiesP1,
  enableFec,
  setEnableFec,
  enableAimd,
  setEnableAimd,
  answerInput,
  setAnswerInput,
  onStartHost,
  onStopHost,
  onCreateInvite,
  onAcceptAnswer,
  onCopyText,
  onSetAudioMuted,
  onPanicRevoke,
  onSwitchAudioSystem,
  onSetHostP1,
  onSetPermissions,
  onReassignSeat,
  onKickGuest,
}) => {
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const triggerCopyFeedback = (id: string, text: string, label: string) => {
    onCopyText(text, label);
    setCopiedId(id);
    window.setTimeout(() => {
      setCopiedId((cur) => (cur === id ? null : cur));
    }, 1600);
  };

  const monitorOptions: Array<HardwareSelectOption<number>> = useMemo(
    () =>
      (diag?.monitors ?? []).map((m) => ({
        value: m.index,
        label: `${m.name}${m.adapter_desc ? ` · ${m.adapter_desc}` : ""}`,
        meta: `${m.width}×${m.height}${m.is_virtual_display ? " 虚拟屏" : ""}`,
      })),
    [diag]
  );

  const windowOptions: Array<HardwareSelectOption<number>> = useMemo(
    () =>
      (diag?.windows ?? []).map((w) => ({
        value: w.hwnd,
        label: w.title || w.exe_name || `窗口 ${w.hwnd}`,
        meta: `${w.exe_name || "PID"} · ${w.pid}`,
      })),
    [diag]
  );

  const processOptions: Array<HardwareSelectOption<number>> = useMemo(() => {
    if (!diag) return [];
    const unique = new Map<number, { pid: number; name: string }>();
    for (const p of diag.processes) {
      unique.set(p.pid, p);
    }
    return Array.from(unique.values()).map((p) => ({
      value: p.pid,
      label: p.name,
      meta: `PID ${p.pid}`,
    }));
  }, [diag]);

  const seatReassignOptions: Array<HardwareSelectOption<SeatId>> = useMemo(
    () =>
      SEAT_OPTIONS.map((opt) => ({
        value: opt,
        label: `移至 ${SEAT_LABEL[opt]}`,
      })),
    []
  );

  const currentQuality = QUALITY_PRESETS.find((p) => p.value === quality);
  const audioLabel =
    audioKind === "process" ? "进程防回声" : audioKind === "system" ? "系统音频" : "静音";

  const hasValidWindow =
    selectedWindowHwnd !== 0 &&
    (diag?.windows.some((w) => w.hwnd === selectedWindowHwnd) ?? false);
  const hasValidProcess =
    selectedAudioPid > 0 &&
    ((diag?.processes.some((p) => p.pid === selectedAudioPid) ||
      diag?.windows.some((w) => w.pid === selectedAudioPid)) ??
      false);
  const hasValidMonitor = diag === null || diag.monitors.length > 0;
  const windowSelectionMissing = captureKind === "window" && !hasValidWindow;
  const processSelectionMissing = audioKind === "process" && !hasValidProcess;
  const monitorSelectionMissing = captureKind === "monitor" && !hasValidMonitor;

  const startBlockedReason = windowSelectionMissing
    ? diag === null
      ? "正在检测可用窗口，请稍候..."
      : "未选定有效游戏窗口，请先运行游戏并刷新选择（已禁止自动回退整屏）"
    : processSelectionMissing
    ? diag === null
      ? "正在检测可用音频进程，请稍候..."
      : "未选定有效音频进程，请重新选择目标进程或改为静音（已禁止自动回退系统音频）"
    : monitorSelectionMissing
    ? "未检测到可用显示器，请刷新环境检测"
    : null;

  if (!hostStatus?.running) {
    return (
      <>
        <div className="workspace-scroll">
          <div className="page-header">
            <div>
              <h1 className="page-title">创建同乐房间</h1>
              <div className="page-sub">零服务端 P2P 串流与虚拟手柄共享，最多支持 4 人本地同乐</div>
            </div>
          </div>

          <div className="workbench-split">
            <section className="workbench-col">
              <h2 className="section-heading">房间与音画来源</h2>

              <div className="two-col-inline">
                <div className="field">
                  <label className="field-label">房间名称</label>
                  <input
                    type="text"
                    className="hw-input"
                    value={roomName}
                    onChange={(e) => setRoomName(e.target.value)}
                    placeholder="输入同乐房间名"
                  />
                </div>

                <div className="field">
                  <div className="field-label-row">
                    <label className="field-label">房间密码</label>
                    <span className="field-hint">留空免密</span>
                  </div>
                  <PinInput
                    value={hostPin}
                    onChange={setHostPin}
                    placeholder="例如 1234"
                    ariaLabel="房间 PIN 密码"
                  />
                </div>
              </div>

              <div className="field">
                <span className="field-label">画面采集方式</span>
                <SegmentedDeck
                  value={captureKind}
                  onChange={setCaptureKind}
                  options={[
                    { value: "monitor", label: "整屏捕获 (DXGI)" },
                    { value: "window", label: "单游戏窗口 (WGC)" },
                  ]}
                />
                <span className="field-hint">
                  {captureKind === "monitor"
                    ? "直接采集整块屏幕，延迟最低"
                    : "仅采集目标游戏窗口，切屏聊天不会泄露画面"}
                </span>
              </div>

              {captureKind === "monitor" ? (
                <div className="field">
                  <label className="field-label">选择显示器</label>
                  <HardwareSelect
                    value={selectedMonitor}
                    options={monitorOptions}
                    onChange={setSelectedMonitor}
                    placeholder="选择显示器"
                    emptyText="未检测到可用显示器"
                    ariaLabel="选择显示器"
                  />
                </div>
              ) : (
                <div className="field">
                  <label className="field-label">选择游戏窗口</label>
                  <HardwareSelect
                    value={selectedWindowHwnd}
                    options={windowOptions}
                    onChange={(hwnd) => {
                      setSelectedWindowHwnd(hwnd);
                      const win = diag?.windows.find((w) => w.hwnd === hwnd);
                      if (win && audioKind === "process") {
                        setSelectedAudioPid(win.pid);
                      }
                    }}
                    placeholder="选择游戏窗口"
                    emptyText="未发现可捕获窗口，请先运行游戏"
                    ariaLabel="选择游戏窗口"
                  />
                  {windowSelectionMissing && (
                    <span className="field-hint" style={{ color: "var(--amber, #f59e0b)" }}>
                      {diag === null
                        ? "正在检测可捕获窗口，完成后才能开启单窗口共享"
                        : "当前未选定有效窗口，禁止开房（不会自动切换到整屏共享）"}
                    </span>
                  )}
                </div>
              )}

              <div className="field">
                <span className="field-label">音频采集策略</span>
                <SegmentedDeck
                  value={audioKind}
                  onChange={setAudioKind}
                  options={[
                    { value: "process", label: "游戏进程树" },
                    { value: "system", label: "系统桌面音频" },
                    { value: "disabled", label: "静音" },
                  ]}
                />
                <span className="field-hint">
                  {audioKind === "process"
                    ? "只抓取目标游戏进程声音，避免 KOOK / Discord 语音回声"
                    : audioKind === "system"
                    ? "捕获全部桌面播放声音，兼容任意游戏"
                    : "只传输画面，不传输音频"}
                </span>
              </div>

              {audioKind === "process" && (
                <div className="field">
                  <label className="field-label">目标游戏进程</label>
                  <HardwareSelect
                    value={selectedAudioPid}
                    options={processOptions}
                    onChange={setSelectedAudioPid}
                    placeholder="选择目标游戏进程"
                    emptyText="暂无运行中音频进程"
                    ariaLabel="目标游戏进程"
                  />
                  {processSelectionMissing && (
                    <span className="field-hint" style={{ color: "var(--amber, #f59e0b)" }}>
                      {diag === null
                        ? "正在检测运行中进程，完成后才能开启进程音频采集"
                        : "当前未选定有效进程，请重新选择或切换为静音（不会自动切换到系统音频）"}
                    </span>
                  )}
                </div>
              )}
            </section>

            <section className="workbench-col with-divider">
              <h2 className="section-heading">画质与网络保护</h2>

              <div className="field">
                <span className="field-label">分辨率与帧率</span>
                <SegmentedDeck
                  value={quality}
                  onChange={onSelectQuality}
                  columns={2}
                  options={QUALITY_PRESETS.map((p) => ({
                    value: p.value,
                    label: p.label,
                  }))}
                />
                {quality === "P720Fps30" && (
                  <span className="field-hint">
                    带宽与编解码占用减半，适合校园网、弱网或核显设备保证稳定流畅
                  </span>
                )}
              </div>

              <PrecisionSlider
                label="目标上限码率"
                min={1500}
                max={15000}
                step={500}
                value={bitrateKbps}
                onChange={setBitrateKbps}
                formatValue={(v) => `${(v / 1000).toFixed(1)} Mbps`}
                ticks={[
                  { value: 1500, label: "1.5M" },
                  { value: 6000, label: "6M" },
                  { value: 10000, label: "10M" },
                  { value: 15000, label: "15M" },
                ]}
              />

              <div className="divider-h" />

              <RockerSwitch
                title="关键帧 XOR FEC 抗丢包"
                description="为关键帧与音频包补充轻量冗余，降低丢包花屏"
                checked={enableFec}
                onChange={setEnableFec}
              />

              <RockerSwitch
                title="弱网动态码率自适应 (AIMD)"
                description="网络拥塞或丢包升高时平滑降档，链路恢复后逐步回升"
                checked={enableAimd}
                onChange={setEnableAimd}
              />
            </section>
          </div>
        </div>

        <footer className="launch-bar">
          <RockerSwitch
            title="房主本人保留 P1"
            description="开启后好友将依次分配 P2～P4 虚拟手柄"
            checked={hostOccupiesP1}
            onChange={setHostOccupiesP1}
          />

          <div className="row" style={{ gap: 14 }}>
            <span className="launch-summary-text">
              {startBlockedReason ??
                `${currentQuality?.shortLabel ?? quality} · ${(bitrateKbps / 1000).toFixed(1)} Mbps · ${audioLabel}`}
            </span>
            <button
              type="button"
              className="btn btn-primary btn-lg"
              disabled={busy || startBlockedReason !== null}
              title={startBlockedReason ?? undefined}
              onClick={onStartHost}
            >
              <Play size={14} fill="currentColor" />
              开启房间
            </button>
          </div>
        </footer>
      </>
    );
  }

  return (
    <div className="workspace-scroll">
      <div className="live-stack">
        <div className="room-bar">
          <div className="room-bar-left">
            <span className="status-dot" />
            <span className="room-bar-title">{hostStatus.room_name}</span>
            {hostStatus.requires_pin && <span className="chip amber">密码保护</span>}
            <span className="room-bar-meta">
              {hostStatus.fps.toFixed(1)} fps · {(hostStatus.current_bitrate_kbps / 1000).toFixed(1)} Mbps
            </span>
          </div>

          <div className="row">
            <button
              type="button"
              className="btn"
              onClick={() => onSetAudioMuted(!hostStatus.audio_muted)}
            >
              {hostStatus.audio_muted ? <VolumeX size={14} /> : <Volume2 size={14} />}
              {hostStatus.audio_muted ? "解除静音" : "临时静音"}
            </button>

            <button
              type="button"
              className="btn btn-danger"
              onClick={onPanicRevoke}
              title="全局热键: Ctrl+Alt+Shift+Backspace"
            >
              <ShieldAlert size={14} /> 紧急收回键鼠
            </button>

            <button type="button" className="btn" disabled={busy} onClick={onStopHost}>
              <Power size={14} /> 关闭房间
            </button>
          </div>
        </div>

        {hostStatus.audio_mute_reason === "ProcessExited" && (
          <div className="alert-strip warn">
            <span className="alert-strip-msg">
              <VolumeX size={15} />
              目标游戏进程已退出，已自动静音以防语音回声泄露。
            </span>
            <button type="button" className="btn btn-primary btn-sm" onClick={onSwitchAudioSystem}>
              切回系统桌面音频
            </button>
          </div>
        )}

        <div className="channel-grid">
          <section className="surface-box">
            <div className="surface-head">
              <span className="surface-title">直连与局域网地址</span>
              <span className="chip mono">端口 {hostStatus.listen_v4_port}</span>
            </div>

            <div className="addr-list">
              {hostStatus.local_addrs.length === 0 ? (
                <span className="field-hint">
                  好友可通过局域网扫描自动发现，或连接 127.0.0.1:{hostStatus.listen_v4_port}
                </span>
              ) : (
                hostStatus.local_addrs.map((c, idx) => {
                  const chipId = `addr-${idx}`;
                  const isCopied = copiedId === chipId;
                  return (
                    <button
                      key={idx}
                      type="button"
                      className="addr-btn"
                      onClick={() => triggerCopyFeedback(chipId, c.addr, `${c.kind} 地址`)}
                      title="点击复制该地址"
                    >
                      {isCopied ? (
                        <Check size={12} color="var(--green)" />
                      ) : (
                        <ClipboardCopy size={12} color="var(--text-secondary)" />
                      )}
                      <span className="addr-kind">{c.kind}</span>
                      <span>{isCopied ? "已复制" : c.addr}</span>
                    </button>
                  );
                })
              )}
            </div>
          </section>

          <section className="surface-box">
            <div className="surface-head">
              <span className="surface-title">跨网 STUN 口令打洞</span>
              {hostStatus.nat_type && <span className="chip">{NAT_LABEL[hostStatus.nat_type]}</span>}
            </div>

            <div className="row">
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={busy}
                onClick={onCreateInvite}
              >
                生成并复制邀请码
              </button>

              {hostStatus.invite_token && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    triggerCopyFeedback("invite", hostStatus.invite_token!, "RM1:H: 邀请码")
                  }
                >
                  {copiedId === "invite" ? (
                    <Check size={13} color="var(--green)" />
                  ) : (
                    <ClipboardCopy size={13} />
                  )}
                  {copiedId === "invite" ? "已复制" : "再复制"}
                </button>
              )}
            </div>

            {hostStatus.invite_token && (
              <input
                type="text"
                className="hw-input mono"
                readOnly
                value={hostStatus.invite_token}
                onClick={(e) => e.currentTarget.select()}
                title="点击全选邀请码"
              />
            )}

            <div className="row-nowrap">
              <input
                type="text"
                className="hw-input mono flex-1"
                placeholder="粘贴好友发回的 RM1:G:... 回执码"
                value={answerInput}
                onChange={(e) => setAnswerInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && answerInput.trim() && !busy) {
                    onAcceptAnswer();
                  }
                }}
              />
              <button
                type="button"
                className="btn btn-active"
                disabled={busy || !answerInput.trim()}
                onClick={onAcceptAnswer}
              >
                导入打洞
              </button>
            </div>
          </section>
        </div>

        <div className="seats-header">
          <h2 className="section-heading">玩家席位 (P1–P4)</h2>
          <RockerSwitch
            title="房主留用 P1"
            checked={hostStatus.seats[0]?.occupied_by_host ?? hostOccupiesP1}
            onChange={onSetHostP1}
          />
        </div>

        <div className="seats-matrix">
          {hostStatus.seats.map((s) => {
            const sid = s.guest_session_id;
            const occupied = s.occupied_by_host || sid !== null;
            return (
              <div key={s.seat} className={`seat-card ${occupied ? "" : "idle"}`}>
                <div className="seat-top">
                  <div className="seat-id-wrap">
                    <span className="seat-pill" style={{ background: SEAT_COLOR[s.seat] }}>
                      {SEAT_LABEL[s.seat]}
                    </span>
                    <span className="seat-name">
                      {s.occupied_by_host
                        ? "房主本地"
                        : sid !== null
                        ? s.guest_nickname || "好友玩家"
                        : "空闲槽位"}
                    </span>
                  </div>

                  {s.occupied_by_host ? (
                    <span className="chip green">本机直通</span>
                  ) : sid !== null ? (
                    <span className="chip">{s.path_kind ? PATH_LABEL[s.path_kind] : "在线"}</span>
                  ) : (
                    <span className="field-hint">待加入</span>
                  )}
                </div>

                {sid !== null ? (
                  <>
                    <div className="seat-stats-line">
                      RTT {s.rtt_ms.toFixed(1)} ms · 抖动 {s.jitter_ms.toFixed(1)} ms · 丢包{" "}
                      {s.loss_pct.toFixed(1)}%
                    </div>

                    <div className="seat-actions">
                      <div className="row" style={{ gap: 6 }}>
                        <button
                          type="button"
                          className={`btn btn-sm ${s.allow_keyboard ? "btn-active" : ""}`}
                          onClick={() => onSetPermissions(sid, !s.allow_keyboard, s.allow_mouse)}
                        >
                          <Keyboard size={12} /> {s.allow_keyboard ? "键盘已开" : "键盘关"}
                        </button>
                        <button
                          type="button"
                          className={`btn btn-sm ${s.allow_mouse ? "btn-active" : ""}`}
                          onClick={() => onSetPermissions(sid, s.allow_keyboard, !s.allow_mouse)}
                        >
                          <Mouse size={12} /> {s.allow_mouse ? "鼠标已开" : "鼠标关"}
                        </button>
                      </div>

                      <div className="row-nowrap" style={{ minWidth: 164 }}>
                        <div className="flex-1">
                          <HardwareSelect
                            compact
                            value={s.seat}
                            options={seatReassignOptions}
                            onChange={(seat) => onReassignSeat(sid, seat)}
                            ariaLabel={`调整 ${s.guest_nickname || "好友"} 席位`}
                          />
                        </div>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => onKickGuest(sid)}
                        >
                          踢出
                        </button>
                      </div>
                    </div>
                  </>
                ) : s.occupied_by_host ? (
                  <div className="seat-idle-text">房主本地物理手柄与键鼠默认占用此席位</div>
                ) : (
                  <div className="seat-idle-text">等待好友连入后分配此虚拟 Xbox 手柄</div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};
