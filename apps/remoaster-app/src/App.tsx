import React, { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  CheckCircle2,
  ClipboardCopy,
  Gamepad2,
  Keyboard,
  Monitor,
  Mouse,
  Radio,
  RefreshCw,
  ShieldAlert,
  Users,
  Volume2,
  VolumeX,
  Wifi,
} from "lucide-react";
import {
  AudioSourceConfig,
  CaptureSourceConfig,
  EnvironmentDiagnostics,
  GuestJoinConfig,
  GuestStatusSnapshot,
  HostConfig,
  HostStatusSnapshot,
  KeyboardGamepadMap,
  LanRoomInfo,
  NatType,
  NetPathKind,
  QualityPreset,
  SeatId,
  SessionEvent,
  StunJoinPrepResult,
} from "./types";
import { browserEventToVk, DEFAULT_KEYMAP, formatVk, KEYMAP_FIELDS } from "./vkNames";

type TabMode = "host" | "guest" | "keymap";

const NAT_LABEL: Record<NatType, string> = {
  Unknown: "未知 / 离线",
  OpenInternet: "公网直通 (极佳)",
  Cone: "锥形 NAT (可穿透)",
  Symmetric: "对称型 NAT4 (难度高)",
};

const PATH_LABEL: Record<NetPathKind, string> = {
  Lan: "局域网直连",
  VirtualLan: "虚拟局域网",
  DirectIpv6: "IPv6 直连",
  DirectIpv4: "IPv4 直连",
  StunPunched: "STUN P2P 打洞",
};

const SEAT_OPTIONS: SeatId[] = ["Seat1", "Seat2", "Seat3", "Seat4"];

export default function App() {
  const [tab, setTab] = useState<TabMode>("host");
  const [diag, setDiag] = useState<EnvironmentDiagnostics | null>(null);
  const [banner, setBanner] = useState<{ kind: "warn" | "error" | "info"; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [showVigemGuide, setShowVigemGuide] = useState(false);

  // Host form state
  const [roomName, setRoomName] = useState("Remoaster 同乐房间");
  const [hostPin, setHostPin] = useState("");
  const [captureKind, setCaptureKind] = useState<"monitor" | "window">("monitor");
  const [selectedMonitor, setSelectedMonitor] = useState(0);
  const [selectedWindowHwnd, setSelectedWindowHwnd] = useState<number>(0);
  const [audioKind, setAudioKind] = useState<"process" | "system" | "disabled">("system");
  const [selectedAudioPid, setSelectedAudioPid] = useState<number>(0);
  const [quality, setQuality] = useState<QualityPreset>("P720Fps60");
  const [bitrateKbps, setBitrateKbps] = useState(6000);
  const [hostOccupiesP1, setHostOccupiesP1] = useState(true);
  const [enableFec, setEnableFec] = useState(true);
  const [enableAimd, setEnableAimd] = useState(true);

  // Host live state
  const [hostStatus, setHostStatus] = useState<HostStatusSnapshot | null>(null);
  const [answerInput, setAnswerInput] = useState("");

  // Guest form + live state
  const [guestNickname, setGuestNickname] = useState("好友玩家");
  const [guestPin, setGuestPin] = useState("");
  const [directAddr, setDirectAddr] = useState("");
  const [lanRooms, setLanRooms] = useState<LanRoomInfo[]>([]);
  const [scanningLan, setScanningLan] = useState(false);
  const [selectedXInput, setSelectedXInput] = useState<number | null>(0);
  const [useKeyboardGamepad, setUseKeyboardGamepad] = useState(false);
  const [hostTokenInput, setHostTokenInput] = useState("");
  const [stunPrep, setStunPrep] = useState<StunJoinPrepResult | null>(null);
  const [guestStatus, setGuestStatus] = useState<GuestStatusSnapshot | null>(null);

  // Keymap editor state
  const [keymap, setKeymap] = useState<KeyboardGamepadMap>(DEFAULT_KEYMAP);
  const [listeningKey, setListeningKey] = useState<keyof KeyboardGamepadMap | null>(null);

  // Clipboard hint
  const [clipboardTokenHint, setClipboardTokenHint] = useState<string | null>(null);

  const loadDiagnostics = async (probeEncoder: boolean) => {
    try {
      const res = await invoke<EnvironmentDiagnostics>("get_environment_diagnostics", {
        includeEncoderProbe: probeEncoder,
      });
      setDiag(res);
      if (res.windows.length > 0 && selectedWindowHwnd === 0) {
        setSelectedWindowHwnd(res.windows[0].hwnd);
        setSelectedAudioPid(res.windows[0].pid);
      }
      if (res.xinput_indices.length === 0) {
        setSelectedXInput(null);
      } else if (selectedXInput === null) {
        setSelectedXInput(res.xinput_indices[0]);
      }
    } catch (err) {
      setBanner({ kind: "error", text: `环境自检失败: ${String(err)}` });
    }
  };

  useEffect(() => {
    void loadDiagnostics(true);
    void invoke<KeyboardGamepadMap>("load_saved_keymap")
      .then((km) => setKeymap(km))
      .catch(() => {});

    const unlistenPromise = listen<SessionEvent>("session-event", (ev) => {
      const msg = ev.payload;
      if (msg.event === "HostUpdated") {
        setHostStatus(msg.payload);
      } else if (msg.event === "GuestUpdated") {
        setGuestStatus(msg.payload);
      } else if (msg.event === "Alert") {
        setBanner({ kind: "warn", text: msg.payload });
      } else if (msg.event === "PanicRevoked") {
        setBanner({ kind: "info", text: "已触发紧急收回：全部好友键鼠权限已关闭并归零！" });
      } else if (msg.event === "Error") {
        setBanner({ kind: "error", text: msg.payload });
      }
    });

    const onFocus = async () => {
      try {
        const text = (await navigator.clipboard.readText()).trim();
        if (text.startsWith("RM1:H:") || text.startsWith("RM1:G:")) {
          setClipboardTokenHint(text);
        }
      } catch {
        // Clipboard permission ignored silently
      }
    };
    window.addEventListener("focus", onFocus);

    return () => {
      window.removeEventListener("focus", onFocus);
      void unlistenPromise.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!listeningKey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const vk = browserEventToVk(e);
      if (vk === 27) {
        setListeningKey(null);
        return;
      }
      const next = { ...keymap, [listeningKey]: vk };
      setKeymap(next);
      setListeningKey(null);
      void invoke("save_keymap", { map: next });
      if (guestStatus?.connected) {
        void invoke("guest_set_keyboard_gamepad", {
          enabled: useKeyboardGamepad,
          map: next,
        });
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [listeningKey, keymap, guestStatus, useKeyboardGamepad]);

  const copyText = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setBanner({ kind: "info", text: `已复制 ${label}` });
    } catch {
      setBanner({ kind: "warn", text: "无法自动写入剪贴板，请手动全选复制" });
    }
  };

  const buildHostConfig = (): HostConfig => {
    const capture: CaptureSourceConfig =
      captureKind === "window" && selectedWindowHwnd !== 0
        ? {
            kind: "Window",
            hwnd: selectedWindowHwnd,
            pid: diag?.windows.find((w) => w.hwnd === selectedWindowHwnd)?.pid ?? 0,
          }
        : { kind: "Monitor", monitor_index: selectedMonitor };

    const audio: AudioSourceConfig =
      audioKind === "process" && selectedAudioPid > 0
        ? { kind: "ProcessTree", pid: selectedAudioPid }
        : audioKind === "disabled"
        ? { kind: "Disabled" }
        : { kind: "SystemLoopback" };

    return {
      room_name: roomName.trim() || "Remoaster 房间",
      port: null,
      pin: hostPin.trim() || null,
      capture,
      audio,
      quality,
      bitrate_kbps: bitrateKbps,
      host_occupies_p1: hostOccupiesP1,
      enable_fec: enableFec,
      enable_aimd: enableAimd,
      stun_servers: diag?.default_stun_servers ?? [],
    };
  };

  const buildGuestConfig = (): GuestJoinConfig => ({
    nickname: guestNickname.trim() || "好友",
    pin: guestPin.trim() || null,
    selected_xinput_index: useKeyboardGamepad ? null : selectedXInput,
    keyboard_gamepad_enabled: useKeyboardGamepad,
    keymap,
    headless: false,
  });

  const handleStartHost = async () => {
    setBusy(true);
    setBanner(null);
    try {
      const snap = await invoke<HostStatusSnapshot>("host_start", { config: buildHostConfig() });
      setHostStatus(snap);
    } catch (e) {
      setBanner({ kind: "error", text: `开房失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleStopHost = async () => {
    setBusy(true);
    try {
      await invoke("host_stop");
      setHostStatus(null);
    } finally {
      setBusy(false);
    }
  };

  const handleCreateInvite = async () => {
    setBusy(true);
    try {
      const snap = await invoke<HostStatusSnapshot>("host_create_invite");
      setHostStatus(snap);
      if (snap.invite_token) {
        await copyText(snap.invite_token, "RM1:H: 邀请码");
      }
    } catch (e) {
      setBanner({ kind: "error", text: `生成邀请码失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleAcceptAnswer = async (rawToken?: string) => {
    const token = (rawToken ?? answerInput).trim();
    if (!token) return;
    setBusy(true);
    try {
      await invoke("host_accept_answer", { token });
      setAnswerInput("");
      setClipboardTokenHint(null);
      setBanner({ kind: "info", text: "已导入回执码，正在并发发起 P2P 打洞握手..." });
    } catch (e) {
      setBanner({ kind: "error", text: `导入回执码失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleScanLan = async () => {
    setScanningLan(true);
    try {
      const rooms = await invoke<LanRoomInfo[]>("guest_scan_lan", { scanMs: 1200 });
      setLanRooms(rooms);
    } catch (e) {
      setBanner({ kind: "error", text: `局域网扫描失败: ${String(e)}` });
    } finally {
      setScanningLan(false);
    }
  };

  const handleJoinDirect = async (target?: string) => {
    const addrStr = (target ?? directAddr).trim();
    if (!addrStr) return;
    setBusy(true);
    setBanner(null);
    try {
      const snap = await invoke<GuestStatusSnapshot>("guest_join_direct", {
        addrStr,
        config: buildGuestConfig(),
      });
      setGuestStatus(snap);
    } catch (e) {
      setBanner({ kind: "error", text: `直连加入失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handlePrepareStun = async (rawInvite?: string) => {
    const hostToken = (rawInvite ?? hostTokenInput).trim();
    if (!hostToken) return;
    setBusy(true);
    setBanner(null);
    try {
      const prep = await invoke<StunJoinPrepResult>("guest_prepare_stun", {
        hostToken,
        stunServers: diag?.default_stun_servers ?? [],
      });
      setStunPrep(prep);
      setClipboardTokenHint(null);
      await copyText(prep.answer_token, "RM1:G: 回执码");
    } catch (e) {
      setBanner({ kind: "error", text: `解析邀请码失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleConnectStun = async () => {
    setBusy(true);
    setBanner(null);
    try {
      const snap = await invoke<GuestStatusSnapshot>("guest_connect_stun", {
        config: buildGuestConfig(),
      });
      setGuestStatus(snap);
    } catch (e) {
      setBanner({ kind: "error", text: `P2P 穿透连接超时或失败: ${String(e)}` });
    } finally {
      setBusy(false);
    }
  };

  const handleDisconnectGuest = async () => {
    setBusy(true);
    try {
      await invoke("guest_disconnect");
      setGuestStatus(null);
      setStunPrep(null);
    } finally {
      setBusy(false);
    }
  };

  const selectableProcesses = useMemo(() => {
    if (!diag) return [];
    const unique = new Map<number, { pid: number; name: string }>();
    for (const p of diag.processes) {
      unique.set(p.pid, p);
    }
    return Array.from(unique.values());
  }, [diag]);

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <div className="brand-mark">R</div>
          <div>
            <div className="brand-title">Remoaster</div>
            <div className="brand-sub">零服务端 · 混合 GPU 硬编硬解 · 超低延迟 P2P 同乐</div>
          </div>
        </div>

        <div className="diag-badges">
          {diag && (
            <button
              className={`badge ${diag.vigem.installed ? "ok" : "warn"}`}
              onClick={() => {
                if (!diag.vigem.installed) setShowVigemGuide((v) => !v);
              }}
              title={diag.vigem.message}
            >
              {diag.vigem.installed ? <CheckCircle2 size={14} /> : <AlertTriangle size={14} />}
              {diag.vigem.installed ? "ViGEmBus 就绪" : "缺少 ViGEmBus 驱动 (点击安装)"}
            </button>
          )}

          {diag?.encoder ? (
            <span className="badge info" title={`模式: ${diag.encoder.mode}`}>
              <Monitor size={14} />
              {diag.encoder.name} ({diag.encoder.mode === "D3D11ZeroCopyHw" ? "GPU 零拷贝" : diag.encoder.mode})
            </span>
          ) : (
            <span className="badge">
              <Monitor size={14} />
              {diag?.encoder_error ? "编码器探测异常" : "正在探测显卡编码器..."}
            </span>
          )}

          <button
            className="btn"
            onClick={() => void loadDiagnostics(false)}
            title="刷新显示器 / 窗口 / 进程 / 驱动状态"
          >
            <RefreshCw size={14} /> 刷新设备
          </button>
        </div>
      </header>

      {showVigemGuide && diag && !diag.vigem.installed && (
        <div className="alert-banner">
          <div>
            <strong>需要安装 ViGEmBus 虚拟手柄驱动</strong>：房主端依赖开源 ViGEmBus 为好友模拟 P1～P4 Xbox 360 手柄。安装后点击右上角「刷新设备」即可。
          </div>
          <button className="btn btn-primary" onClick={() => void invoke("open_vigem_releases")}>
            打开官方下载页
          </button>
        </div>
      )}

      {banner && (
        <div className={`alert-banner ${banner.kind === "error" ? "error" : ""}`}>
          <span>{banner.text}</span>
          <button className="btn" onClick={() => setBanner(null)}>
            关闭
          </button>
        </div>
      )}

      {clipboardTokenHint && (
        <div className="alert-banner">
          <span>
            检测到剪贴板中有{" "}
            <strong>
              {clipboardTokenHint.startsWith("RM1:H:") ? "房主邀请码 (RM1:H:)" : "好友回执码 (RM1:G:)"}
            </strong>
          </span>
          <div className="row">
            {clipboardTokenHint.startsWith("RM1:H:") ? (
              <button
                className="btn btn-primary"
                onClick={() => {
                  setTab("guest");
                  setHostTokenInput(clipboardTokenHint);
                  void handlePrepareStun(clipboardTokenHint);
                }}
              >
                导入邀请码并生成回执
              </button>
            ) : (
              <button
                className="btn btn-primary"
                disabled={!hostStatus?.running}
                onClick={() => {
                  setTab("host");
                  setAnswerInput(clipboardTokenHint);
                  void handleAcceptAnswer(clipboardTokenHint);
                }}
              >
                导入回执码并打洞
              </button>
            )}
            <button className="btn" onClick={() => setClipboardTokenHint(null)}>
              忽略
            </button>
          </div>
        </div>
      )}

      <nav className="tabs">
        <button className={`tab-btn ${tab === "host" ? "active" : ""}`} onClick={() => setTab("host")}>
          <Radio size={15} /> 我要当房主 (Host)
        </button>
        <button className={`tab-btn ${tab === "guest" ? "active" : ""}`} onClick={() => setTab("guest")}>
          <Gamepad2 size={15} /> 加入房间 (Guest)
        </button>
        <button className={`tab-btn ${tab === "keymap" ? "active" : ""}`} onClick={() => setTab("keymap")}>
          <Keyboard size={15} /> 键盘模拟手柄映射
        </button>
      </nav>

      {tab === "host" && !hostStatus?.running && (
        <div className="grid-3">
          <section className="card">
            <div className="card-title">
              <span>1. 房间与座位设置</span>
              <Users size={16} />
            </div>
            <div className="field">
              <label>房间名称</label>
              <input type="text" value={roomName} onChange={(e) => setRoomName(e.target.value)} />
            </div>
            <div className="field">
              <label>房间 PIN 密码（可选，留空为免密）</label>
              <input
                type="password"
                placeholder="例如 1234"
                value={hostPin}
                onChange={(e) => setHostPin(e.target.value)}
              />
            </div>
            <div className="toggle-line">
              <span>房主本人保留 P1（好友分配 P2～P4）</span>
              <input
                type="checkbox"
                checked={hostOccupiesP1}
                onChange={(e) => setHostOccupiesP1(e.target.checked)}
              />
            </div>
          </section>

          <section className="card">
            <div className="card-title">
              <span>2. 画面与防回声源</span>
              <Volume2 size={16} />
            </div>
            <div className="field">
              <label>画面采集方式</label>
              <select
                value={captureKind}
                onChange={(e) => setCaptureKind(e.target.value as "monitor" | "window")}
              >
                <option value="monitor">整屏捕获 (DXGI 最低延迟)</option>
                <option value="window">单游戏窗口捕获 (WGC 切屏不泄露)</option>
              </select>
            </div>
            {captureKind === "monitor" ? (
              <div className="field">
                <label>选择显示器</label>
                <select
                  value={selectedMonitor}
                  onChange={(e) => setSelectedMonitor(Number(e.target.value))}
                >
                  {(diag?.monitors ?? []).map((m) => (
                    <option key={m.index} value={m.index}>
                      {m.name} ({m.width}×{m.height}) - {m.adapter_desc}
                      {m.is_virtual_display ? " [虚拟屏]" : ""}
                    </option>
                  ))}
                </select>
              </div>
            ) : (
              <div className="field">
                <label>选择游戏窗口</label>
                <select
                  value={selectedWindowHwnd}
                  onChange={(e) => {
                    const hwnd = Number(e.target.value);
                    setSelectedWindowHwnd(hwnd);
                    const win = diag?.windows.find((w) => w.hwnd === hwnd);
                    if (win && audioKind === "process") {
                      setSelectedAudioPid(win.pid);
                    }
                  }}
                >
                  {(diag?.windows ?? []).map((w) => (
                    <option key={w.hwnd} value={w.hwnd}>
                      [{w.exe_name || `PID:${w.pid}`}] {w.title}
                    </option>
                  ))}
                </select>
              </div>
            )}

            <div className="field">
              <label>音频采集策略（消除 KOOK/Discord 回声）</label>
              <select
                value={audioKind}
                onChange={(e) => setAudioKind(e.target.value as "process" | "system" | "disabled")}
              >
                <option value="process">仅抓取游戏进程树声音（推荐 · 零回声）</option>
                <option value="system">全系统桌面音频（通用兼容）</option>
                <option value="disabled">静音（不传声音）</option>
              </select>
            </div>
            {audioKind === "process" && (
              <div className="field">
                <label>目标游戏进程</label>
                <select
                  value={selectedAudioPid}
                  onChange={(e) => setSelectedAudioPid(Number(e.target.value))}
                >
                  {selectableProcesses.map((p) => (
                    <option key={p.pid} value={p.pid}>
                      {p.name} (PID {p.pid})
                    </option>
                  ))}
                </select>
              </div>
            )}
          </section>

          <section className="card">
            <div className="card-title">
              <span>3. 画质、帧率与抗弱网</span>
              <Wifi size={16} />
            </div>
            <div className="field">
              <label>分辨率与帧率预设</label>
              <select
                value={quality}
                onChange={(e) => {
                  const p = e.target.value as QualityPreset;
                  setQuality(p);
                  setBitrateKbps(p === "P720Fps60" ? 6000 : p === "P720Fps120" ? 10000 : 12000);
                }}
              >
                <option value="P720Fps60">1280×720 @ 60fps（推荐 · 最稳最低延迟）</option>
                <option value="P720Fps120">1280×720 @ 120fps（高刷动作/格斗）</option>
                <option value="P1080Fps60">1920×1080 @ 60fps（高清画质）</option>
              </select>
            </div>
            <div className="field">
              <label>目标上限码率：{(bitrateKbps / 1000).toFixed(1)} Mbps</label>
              <input
                type="range"
                min={2000}
                max={15000}
                step={500}
                value={bitrateKbps}
                onChange={(e) => setBitrateKbps(Number(e.target.value))}
              />
            </div>
            <div className="toggle-line">
              <span>关键帧 XOR FEC 抗丢包保护</span>
              <input type="checkbox" checked={enableFec} onChange={(e) => setEnableFec(e.target.checked)} />
            </div>
            <div className="toggle-line">
              <span>AIMD 弱网动态码率自适应</span>
              <input type="checkbox" checked={enableAimd} onChange={(e) => setEnableAimd(e.target.checked)} />
            </div>
            <button className="btn btn-primary" disabled={busy} onClick={() => void handleStartHost()}>
              开启同乐房间
            </button>
          </section>
        </div>
      )}

      {tab === "host" && hostStatus?.running && (
        <>
          <section className="card">
            <div className="card-title">
              <span>房间运行中：{hostStatus.room_name}</span>
              <div className="row">
                <span className="badge info">
                  {hostStatus.fps.toFixed(1)} fps · {(hostStatus.current_bitrate_kbps / 1000).toFixed(1)} Mbps
                </span>
                <button
                  className="btn"
                  onClick={() => void invoke("host_set_audio_muted", { muted: !hostStatus.audio_muted })}
                >
                  {hostStatus.audio_muted ? <VolumeX size={14} /> : <Volume2 size={14} />}
                  {hostStatus.audio_muted ? "解除静音" : "临时静音"}
                </button>
                <button
                  className="btn btn-danger"
                  onClick={() => void invoke("host_panic_revoke")}
                  title="全局热键: Ctrl+Alt+Shift+Backspace"
                >
                  <ShieldAlert size={14} /> 紧急收回全部键鼠
                </button>
                <button className="btn" disabled={busy} onClick={() => void handleStopHost()}>
                  关闭房间
                </button>
              </div>
            </div>

            {hostStatus.audio_mute_reason === "ProcessExited" && (
              <div className="alert-banner">
                <span>原游戏进程已退出，已自动静音防止语音回声泄露。可一键切回系统音频继续：</span>
                <button
                  className="btn btn-primary"
                  onClick={() =>
                    void invoke("host_switch_audio", { audio: { kind: "SystemLoopback" } })
                  }
                >
                  切回系统桌面音频
                </button>
              </div>
            )}

            <div className="grid-2">
              <div className="card" style={{ background: "var(--bg)" }}>
                <div className="card-title">
                  <span>方式一：局域网 / IPv6 / 虚拟局域网直连</span>
                  <span className="badge">端口 {hostStatus.listen_v4_port}</span>
                </div>
                <div className="row">
                  {hostStatus.local_addrs.length === 0 && (
                    <span className="brand-sub">可直接使用局域网发现或 127.0.0.1:{hostStatus.listen_v4_port}</span>
                  )}
                  {hostStatus.local_addrs.map((c, idx) => (
                    <button
                      key={idx}
                      className="btn mono"
                      onClick={() => void copyText(c.addr, `${c.kind} 地址`)}
                    >
                      <ClipboardCopy size={12} /> [{c.kind}] {c.addr}
                    </button>
                  ))}
                </div>
              </div>

              <div className="card" style={{ background: "var(--bg)" }}>
                <div className="card-title">
                  <span>方式二：跨网 STUN 口令打洞（零服务端）</span>
                  {hostStatus.nat_type && <span className="badge info">{NAT_LABEL[hostStatus.nat_type]}</span>}
                </div>
                <div className="row">
                  <button className="btn btn-primary" disabled={busy} onClick={() => void handleCreateInvite()}>
                    生成并复制 RM1:H 邀请码
                  </button>
                  {hostStatus.invite_token && (
                    <button
                      className="btn"
                      onClick={() => void copyText(hostStatus.invite_token!, "邀请码")}
                    >
                      <ClipboardCopy size={14} /> 再复制一次
                    </button>
                  )}
                </div>
                {hostStatus.invite_token && (
                  <textarea
                    className="mono"
                    rows={2}
                    readOnly
                    value={hostStatus.invite_token}
                  />
                )}
                <div className="row">
                  <input
                    type="text"
                    className="mono"
                    placeholder="粘贴好友发回的 RM1:G:... 回执码"
                    value={answerInput}
                    onChange={(e) => setAnswerInput(e.target.value)}
                  />
                  <button
                    className="btn btn-emerald"
                    disabled={busy || !answerInput.trim()}
                    onClick={() => void handleAcceptAnswer()}
                  >
                    导入打洞
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section className="card">
            <div className="card-title">
              <span>P1～P4 手柄槽位与安全控制台</span>
              <div className="row">
                <label className="row" style={{ fontSize: 12, color: "var(--text-muted)" }}>
                  <input
                    type="checkbox"
                    checked={hostStatus.seats[0]?.occupied_by_host ?? hostOccupiesP1}
                    onChange={(e) => void invoke("host_set_p1", { occupies: e.target.checked })}
                  />
                  房主留用 P1
                </label>
              </div>
            </div>

            <div className="grid-4">
              {hostStatus.seats.map((s) => {
                const sid = s.guest_session_id;
                return (
                  <div
                    key={s.seat}
                    className={`seat-card ${s.occupied_by_host || sid !== null ? "active" : ""}`}
                  >
                    <div className="seat-header">
                      <span className="seat-tag">P{SEAT_OPTIONS.indexOf(s.seat) + 1}</span>
                      {s.occupied_by_host ? (
                        <span className="badge ok">房主本地</span>
                      ) : sid !== null ? (
                        <span className="badge info">{s.path_kind ? PATH_LABEL[s.path_kind] : "在线"}</span>
                      ) : (
                        <span className="brand-sub">空闲槽位</span>
                      )}
                    </div>

                    {sid !== null ? (
                      <>
                        <div style={{ fontWeight: 700 }}>{s.guest_nickname || "好友"}</div>
                        <div className="metrics-line">
                          <span>RTT {s.rtt_ms.toFixed(1)}ms</span>
                          <span>抖动 {s.jitter_ms.toFixed(1)}ms</span>
                          <span>丢包 {s.loss_pct.toFixed(1)}%</span>
                        </div>
                        <div className="row">
                          <button
                            className={`btn ${s.allow_keyboard ? "btn-emerald" : ""}`}
                            onClick={() =>
                              void invoke("host_set_permissions", {
                                sessionId: sid,
                                allowKeyboard: !s.allow_keyboard,
                                allowMouse: s.allow_mouse,
                              })
                            }
                          >
                            <Keyboard size={13} /> {s.allow_keyboard ? "键盘已开" : "键盘关"}
                          </button>
                          <button
                            className={`btn ${s.allow_mouse ? "btn-emerald" : ""}`}
                            onClick={() =>
                              void invoke("host_set_permissions", {
                                sessionId: sid,
                                allowKeyboard: s.allow_keyboard,
                                allowMouse: !s.allow_mouse,
                              })
                            }
                          >
                            <Mouse size={13} /> {s.allow_mouse ? "鼠标已开" : "鼠标关"}
                          </button>
                        </div>
                        <div className="row">
                          <select
                            value={s.seat}
                            onChange={(e) =>
                              void invoke("host_reassign_seat", {
                                sessionId: sid,
                                seat: e.target.value as SeatId,
                              })
                            }
                          >
                            {SEAT_OPTIONS.map((opt, idx) => (
                              <option key={opt} value={opt}>
                                移至 P{idx + 1}
                              </option>
                            ))}
                          </select>
                          <button
                            className="btn btn-danger"
                            onClick={() => void invoke("host_kick_guest", { sessionId: sid })}
                          >
                            踢出
                          </button>
                        </div>
                      </>
                    ) : !s.occupied_by_host ? (
                      <div className="brand-sub" style={{ padding: "18px 0" }}>
                        等待好友连入分配此虚拟手柄...
                      </div>
                    ) : (
                      <div className="brand-sub" style={{ padding: "18px 0" }}>
                        房主本地物理手柄/键鼠默认使用此槽位
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        </>
      )}

      {tab === "guest" && !guestStatus?.connected && (
        <div className="grid-2">
          <section className="card">
            <div className="card-title">
              <span>1. 玩家身份与手柄设置</span>
              <Gamepad2 size={16} />
            </div>
            <div className="grid-2">
              <div className="field">
                <label>我的昵称</label>
                <input
                  type="text"
                  value={guestNickname}
                  onChange={(e) => setGuestNickname(e.target.value)}
                />
              </div>
              <div className="field">
                <label>房间 PIN（无密码留空）</label>
                <input
                  type="password"
                  placeholder="4 位密码"
                  value={guestPin}
                  onChange={(e) => setGuestPin(e.target.value)}
                />
              </div>
            </div>

            <div className="toggle-line">
              <span>没有手柄？启用「键盘模拟虚拟 Xbox 手柄」</span>
              <input
                type="checkbox"
                checked={useKeyboardGamepad}
                onChange={(e) => setUseKeyboardGamepad(e.target.checked)}
              />
            </div>

            {!useKeyboardGamepad && (
              <div className="field">
                <label>选择本地 XInput 手柄槽位</label>
                <select
                  value={selectedXInput ?? ""}
                  onChange={(e) =>
                    setSelectedXInput(e.target.value === "" ? null : Number(e.target.value))
                  }
                >
                  {(diag?.xinput_indices ?? []).length === 0 ? (
                    <option value="">未检测到本地手柄（可开启上方键盘映射）</option>
                  ) : (
                    (diag?.xinput_indices ?? []).map((idx) => (
                      <option key={idx} value={idx}>
                        本地 XInput 手柄 #{idx + 1}
                      </option>
                    ))
                  )}
                </select>
              </div>
            )}

            <hr style={{ borderColor: "var(--border)", width: "100%", margin: "4px 0" }} />

            <div className="card-title">
              <span>方式一：局域网自动发现 / IP 直连</span>
              <button className="btn" disabled={scanningLan} onClick={() => void handleScanLan()}>
                <RefreshCw size={13} /> {scanningLan ? "扫描中..." : "扫描局域网"}
              </button>
            </div>

            {lanRooms.map((r, i) => (
              <div
                key={i}
                className="lan-item"
                onClick={() => {
                  setDirectAddr(r.addr);
                  void handleJoinDirect(r.addr);
                }}
              >
                <div>
                  <strong>{r.room_name}</strong>{" "}
                  <span className="brand-sub">({r.host_name})</span>
                </div>
                <div className="row">
                  <span className="badge">{r.occupied_seats}/{r.max_seats} 人</span>
                  {r.requires_pin && <span className="badge warn">需 PIN</span>}
                  <span className="mono">{r.addr}</span>
                </div>
              </div>
            ))}

            <div className="row">
              <input
                type="text"
                className="mono"
                placeholder="输入直连地址，如 192.168.1.50:47891 或 [IPv6]:47891"
                value={directAddr}
                onChange={(e) => setDirectAddr(e.target.value)}
              />
              <button
                className="btn btn-primary"
                disabled={busy || !directAddr.trim()}
                onClick={() => void handleJoinDirect()}
              >
                直连加入
              </button>
            </div>
          </section>

          <section className="card">
            <div className="card-title">
              <span>方式二：跨网 STUN 口令打洞加入</span>
              <Wifi size={16} />
            </div>
            <div className="field">
              <label>第 1 步：粘贴房主发来的 RM1:H: 邀请码</label>
              <textarea
                className="mono"
                rows={3}
                placeholder="RM1:H:..."
                value={hostTokenInput}
                onChange={(e) => setHostTokenInput(e.target.value)}
              />
            </div>
            <button
              className="btn btn-primary"
              disabled={busy || !hostTokenInput.trim()}
              onClick={() => void handlePrepareStun()}
            >
              解析并生成 RM1:G 回执码
            </button>

            {stunPrep && (
              <div className="card" style={{ background: "var(--bg)" }}>
                <div className="row">
                  <span className="badge info">房主 NAT: {NAT_LABEL[stunPrep.host_nat_type]}</span>
                  <span className="badge info">我的 NAT: {NAT_LABEL[stunPrep.guest_nat_type]}</span>
                </div>
                {stunPrep.both_symmetric_warning && (
                  <div className="alert-banner">
                    检测到双方均为 IPv4 对称型 NAT 且无可用 IPv6，直穿成功率较低；建议换非对称 NAT 一方开房或开启虚拟局域网。
                  </div>
                )}
                <div className="field">
                  <label>第 2 步：把下方回执码发给房主导入，然后点击开始连接</label>
                  <textarea className="mono" rows={2} readOnly value={stunPrep.answer_token} />
                </div>
                <div className="row">
                  <button
                    className="btn"
                    onClick={() => void copyText(stunPrep.answer_token, "RM1:G: 回执码")}
                  >
                    <ClipboardCopy size={13} /> 复制回执码
                  </button>
                  <button
                    className="btn btn-emerald"
                    disabled={busy}
                    onClick={() => void handleConnectStun()}
                  >
                    房主已导入，开始打洞连接！
                  </button>
                </div>
              </div>
            )}
          </section>
        </div>
      )}

      {tab === "guest" && guestStatus?.connected && (
        <section className="card">
          <div className="card-title">
            <span>已连接房间：{guestStatus.room_name}</span>
            <div className="row">
              <span className="badge ok">
                座位 {guestStatus.seat ? `P${SEAT_OPTIONS.indexOf(guestStatus.seat) + 1}` : "分配中"}
              </span>
              {guestStatus.path_kind && (
                <span className="badge info">{PATH_LABEL[guestStatus.path_kind]}</span>
              )}
              <button className="btn btn-danger" disabled={busy} onClick={() => void handleDisconnectGuest()}>
                断开联机
              </button>
            </div>
          </div>

          <div className="grid-4">
            <div className="seat-card">
              <span className="brand-sub">端到端延迟 / 抖动</span>
              <strong>{guestStatus.rtt_ms.toFixed(1)} ms / {guestStatus.jitter_ms.toFixed(1)} ms</strong>
            </div>
            <div className="seat-card">
              <span className="brand-sub">丢包率 / 帧率</span>
              <strong>{guestStatus.loss_pct.toFixed(1)}% / {guestStatus.fps.toFixed(0)} fps</strong>
            </div>
            <div className="seat-card">
              <span className="brand-sub">硬解耗时 / 房主编码</span>
              <strong>{guestStatus.decode_ms.toFixed(1)} ms · {guestStatus.encoder_backend || "-"}</strong>
            </div>
            <div className="seat-card">
              <span className="brand-sub">输入权限状态</span>
              <strong>
                手柄开 · 键盘{guestStatus.allow_keyboard ? "开" : "关"} · 鼠标{guestStatus.allow_mouse ? "开" : "关"}
              </strong>
            </div>
          </div>

          <div className="row">
            <button
              className={`btn ${guestStatus.keyboard_gamepad_enabled ? "btn-emerald" : ""}`}
              onClick={() => {
                const next = !guestStatus.keyboard_gamepad_enabled;
                setUseKeyboardGamepad(next);
                void invoke("guest_set_keyboard_gamepad", { enabled: next, map: keymap });
              }}
            >
              <Keyboard size={14} />{" "}
              {guestStatus.keyboard_gamepad_enabled ? "键盘模拟手柄: 开启" : "键盘模拟手柄: 关闭"}
            </button>

            <button
              className={`btn ${guestStatus.pointer_locked ? "btn-emerald" : ""}`}
              disabled={!guestStatus.allow_mouse}
              onClick={() =>
                void invoke("guest_set_pointer_lock", { locked: !guestStatus.pointer_locked })
              }
            >
              <Mouse size={14} />{" "}
              {guestStatus.pointer_locked ? "取消 3D 相对鼠标锁定" : "开启 3D 相对鼠标锁定"}
            </button>

            <span className="brand-sub">
              播放窗快捷键：<code>F11</code> 全屏 · <code>Ctrl+Shift+O</code> 显隐诊断 HUD ·{" "}
              <code>Ctrl+Alt</code> 释放鼠标锁定
            </span>
          </div>
        </section>
      )}

      {tab === "keymap" && (
        <section className="card">
          <div className="card-title">
            <span>键盘模拟虚拟 Xbox 360 手柄映射配置</span>
            <div className="row">
              <button
                className="btn"
                onClick={() => {
                  setKeymap(DEFAULT_KEYMAP);
                  void invoke("save_keymap", { map: DEFAULT_KEYMAP });
                  setBanner({ kind: "info", text: "已恢复默认键位并保存" });
                }}
              >
                恢复默认键位
              </button>
            </div>
          </div>
          <div className="brand-sub">
            点击下方任意手柄按键后，按下键盘上的目标按键即可重新绑定（按 Esc 取消）。此映射仅在原生播放窗口激活时生效。
          </div>
          <div className="keymap-grid">
            {KEYMAP_FIELDS.map(({ key, label }) => {
              const isListening = listeningKey === key;
              return (
                <div
                  key={key}
                  className={`keymap-cell ${isListening ? "listening" : ""}`}
                  onClick={() => setListeningKey(key)}
                >
                  <span>{label}</span>
                  <span className="kbd">{isListening ? "请按键..." : formatVk(keymap[key])}</span>
                </div>
              );
            })}
          </div>
        </section>
      )}
    </div>
  );
}
