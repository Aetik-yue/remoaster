import React, { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Check, Clipboard, Download, Info, X } from "lucide-react";
import {
  BackgroundConfig,
  DEFAULT_BACKGROUND_CONFIG,
  buildBackdropMediaStyle,
  clearBackgroundImageBlob,
  loadBackgroundConfig,
  loadBackgroundImageBlob,
  saveBackgroundConfig,
  saveBackgroundImageBlob,
} from "./background";
import { ConsoleRail, TabMode } from "./components/ConsoleRail";
import { GuestView } from "./components/GuestView";
import { HostView } from "./components/HostView";
import { KeymapStudio } from "./components/KeymapStudio";
import { SettingsView } from "./components/SettingsView";
import { TitleBar } from "./components/TitleBar";
import { QUALITY_PRESETS, isTauriRuntime } from "./constants";
import {
  ResolvedTheme,
  ThemePreference,
  applyTheme,
  loadThemePreference,
  nextThemePreference,
  resolveTheme,
  saveThemePreference,
} from "./theme";
import {
  AudioSourceConfig,
  CaptureSourceConfig,
  ConnectProgressEvent,
  EnvironmentDiagnostics,
  GuestJoinConfig,
  GuestStatusSnapshot,
  HostConfig,
  HostStatusSnapshot,
  KeyboardGamepadMap,
  LanRoomInfo,
  QualityPreset,
  RelayStatusSnapshot,
  SeatId,
  SessionEvent,
  StunJoinPrepResult,
  UpdateCheckResult,
  UpdateDownloadProgress,
} from "./types";
import { browserEventToVk, DEFAULT_KEYMAP } from "./vkNames";

export default function App() {
  const [tab, setTab] = useState<TabMode>("host");
  const [diag, setDiag] = useState<EnvironmentDiagnostics | null>(null);
  const [refreshingDiag, setRefreshingDiag] = useState(false);
  const [banner, setBanner] = useState<{ kind: "warn" | "error" | "info"; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [showVigemGuide, setShowVigemGuide] = useState(false);
  const [isMaximized, setIsMaximized] = useState(false);
  const [themePref, setThemePref] = useState<ThemePreference>(() => loadThemePreference());
  const [resolvedTheme, setResolvedTheme] = useState<ResolvedTheme>(() =>
    resolveTheme(loadThemePreference())
  );
  const [bgConfig, setBgConfig] = useState<BackgroundConfig>(() => loadBackgroundConfig());
  const [customImageUrl, setCustomImageUrl] = useState<string | null>(null);
  const customImageUrlRef = useRef<string | null>(null);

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

  // Driverless backup relay state
  const [relayStatus, setRelayStatus] = useState<RelayStatusSnapshot | null>(null);
  const [connectProgress, setConnectProgress] = useState<ConnectProgressEvent | null>(null);

  // App update state
  const [appVersion, setAppVersion] = useState("0.1.7");
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [dismissedUpdateTag, setDismissedUpdateTag] = useState<string | null>(null);
  const [downloadingUpdate, setDownloadingUpdate] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<UpdateDownloadProgress | null>(null);

  const loadDiagnostics = useCallback(async (probeEncoder: boolean) => {
    if (!isTauriRuntime()) return;
    setRefreshingDiag(true);
    try {
      const res = await invoke<EnvironmentDiagnostics>("get_environment_diagnostics", {
        includeEncoderProbe: probeEncoder,
      });
      setDiag(res);
      setSelectedMonitor((cur) =>
        res.monitors.length > 0 && !res.monitors.some((m) => m.index === cur)
          ? res.monitors[0].index
          : cur
      );
      setSelectedWindowHwnd((cur) => {
        if (cur !== 0 && res.windows.some((w) => w.hwnd === cur)) return cur;
        return res.windows.length > 0 ? res.windows[0].hwnd : 0;
      });
      setSelectedAudioPid((cur) => {
        if (
          cur > 0 &&
          (res.processes.some((p) => p.pid === cur) || res.windows.some((w) => w.pid === cur))
        ) {
          return cur;
        }
        if (res.windows.length > 0) return res.windows[0].pid;
        return res.processes.length > 0 ? res.processes[0].pid : 0;
      });
      if (res.xinput_indices.length === 0) {
        setSelectedXInput(null);
      } else {
        setSelectedXInput((cur) => (cur === null ? res.xinput_indices[0] : cur));
      }
    } catch (err) {
      setBanner({ kind: "error", text: `环境自检失败: ${String(err)}` });
    } finally {
      setRefreshingDiag(false);
    }
  }, []);

  const handleCheckUpdate = useCallback(async (silent = false) => {
    if (!isTauriRuntime()) return;
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const res = await invoke<UpdateCheckResult>("check_for_updates");
      setUpdateInfo(res);
      setAppVersion(res.current_version);
      if (res.has_update) {
        if (!silent) {
          setDismissedUpdateTag(null);
          setBanner({
            kind: "info",
            text: `发现新版本 v${res.latest_version}，可点击一键下载并安装`,
          });
        }
      } else if (!silent) {
        setBanner({
          kind: "info",
          text: `当前已是最新版本 (v${res.current_version})`,
        });
      }
    } catch (err) {
      const msg = String(err);
      setUpdateError(msg);
      if (!silent) {
        setBanner({ kind: "error", text: msg });
      }
    } finally {
      setCheckingUpdate(false);
    }
  }, []);

  const handleOpenReleasePage = useCallback(async (url?: string) => {
    if (!isTauriRuntime()) return;
    try {
      await invoke("open_release_page", { url: url ?? null });
    } catch (err) {
      setBanner({ kind: "error", text: `无法打开浏览器: ${String(err)}` });
    }
  }, []);

  const handleInstallUpdate = useCallback(async () => {
    if (!isTauriRuntime() || !updateInfo) return;
    if (!updateInfo.installer_url) {
      await handleOpenReleasePage(updateInfo.release_url);
      return;
    }
    setDownloadingUpdate(true);
    setUpdateError(null);
    setDownloadProgress({
      stage: "connecting",
      downloaded_bytes: 0,
      total_bytes: updateInfo.installer_size,
      percent: 0,
      message: "正在准备下载新版安装包...",
    });
    try {
      await invoke("download_and_install_update", {
        downloadUrl: updateInfo.installer_url,
        fileName:
          updateInfo.installer_name ?? `Remoaster_${updateInfo.latest_version}_x64-setup.exe`,
        expectedSize: updateInfo.installer_size,
      });
    } catch (err) {
      const msg = String(err);
      setDownloadingUpdate(false);
      setDownloadProgress(null);
      setUpdateError(msg);
      setBanner({ kind: "error", text: `下载更新失败: ${msg}` });
    }
  }, [updateInfo, handleOpenReleasePage]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    void loadDiagnostics(true);
    void invoke<string>("get_app_version")
      .then((ver) => setAppVersion(ver))
      .catch(() => {});
    void invoke<KeyboardGamepadMap>("load_saved_keymap")
      .then((km) => setKeymap(km))
      .catch(() => {});
    void invoke<RelayStatusSnapshot>("get_relay_status")
      .then((st) => setRelayStatus(st))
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

    const unlistenProgressPromise = listen<UpdateDownloadProgress>(
      "update-download-progress",
      (ev) => {
        setDownloadProgress(ev.payload);
      }
    );

    const unlistenRelayPromise = listen<RelayStatusSnapshot>("relay-status", (ev) => {
      setRelayStatus(ev.payload);
    });

    const unlistenConnectProgressPromise = listen<ConnectProgressEvent>(
      "connect-progress",
      (ev) => {
        setConnectProgress(ev.payload);
      }
    );

    const autoCheckTimer = window.setTimeout(() => {
      void handleCheckUpdate(true);
    }, 1500);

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
      window.clearTimeout(autoCheckTimer);
      window.removeEventListener("focus", onFocus);
      void unlistenPromise.then((fn) => fn());
      void unlistenProgressPromise.then((fn) => fn());
      void unlistenRelayPromise.then((fn) => fn());
      void unlistenConnectProgressPromise.then((fn) => fn());
    };
  }, [loadDiagnostics, handleCheckUpdate]);

  useEffect(() => {
    setResolvedTheme(applyTheme(themePref));
    saveThemePreference(themePref);

    if (themePref !== "system" || typeof window === "undefined" || !window.matchMedia) {
      return;
    }
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => {
      setResolvedTheme(applyTheme("system"));
    };
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, [themePref]);

  const replaceCustomImageUrl = useCallback((nextUrl: string | null) => {
    if (customImageUrlRef.current) {
      URL.revokeObjectURL(customImageUrlRef.current);
    }
    customImageUrlRef.current = nextUrl;
    setCustomImageUrl(nextUrl);
  }, []);

  useEffect(() => {
    let cancelled = false;
    void loadBackgroundImageBlob().then((blob) => {
      if (cancelled || !blob) return;
      replaceCustomImageUrl(URL.createObjectURL(blob));
    });
    return () => {
      cancelled = true;
      if (customImageUrlRef.current) {
        URL.revokeObjectURL(customImageUrlRef.current);
        customImageUrlRef.current = null;
      }
    };
  }, [replaceCustomImageUrl]);

  useEffect(() => {
    saveBackgroundConfig(bgConfig);
  }, [bgConfig]);

  useEffect(() => {
    if (!banner || banner.kind !== "info") return;
    const timer = window.setTimeout(() => {
      setBanner((cur) => (cur?.kind === "info" ? null : cur));
    }, 3200);
    return () => window.clearTimeout(timer);
  }, [banner]);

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
      if (isTauriRuntime()) {
        void invoke("save_keymap", { map: next });
        if (guestStatus?.connected) {
          void invoke("guest_set_keyboard_gamepad", {
            enabled: useKeyboardGamepad,
            map: next,
          });
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [listeningKey, keymap, guestStatus, useKeyboardGamepad]);

  const handleSelectTab = (next: TabMode) => {
    setListeningKey(null);
    setTab(next);
  };

  const copyText = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setBanner({ kind: "info", text: `已复制 ${label}` });
    } catch {
      setBanner({ kind: "warn", text: "无法自动写入剪贴板，请手动全选复制" });
    }
  };

  const buildHostConfig = (): HostConfig => {
    let capture: CaptureSourceConfig;
    if (captureKind === "window") {
      const selectedWindow =
        selectedWindowHwnd !== 0
          ? diag?.windows.find((w) => w.hwnd === selectedWindowHwnd) ?? null
          : null;
      if (!selectedWindow) {
        throw new Error(
          "未选定有效的游戏窗口，请先运行游戏并刷新选择窗口（已禁止自动回退到整屏共享）"
        );
      }
      capture = {
        kind: "Window",
        hwnd: selectedWindow.hwnd,
        pid: selectedWindow.pid,
      };
    } else {
      if (diag && diag.monitors.length === 0) {
        throw new Error("未检测到可用显示器，请刷新环境检测后重试");
      }
      capture = { kind: "Monitor", monitor_index: selectedMonitor };
    }

    let audio: AudioSourceConfig;
    if (audioKind === "process") {
      const hasValidProcess =
        selectedAudioPid > 0 &&
        Boolean(
          diag?.processes.some((p) => p.pid === selectedAudioPid) ||
            diag?.windows.some((w) => w.pid === selectedAudioPid)
        );
      if (!hasValidProcess) {
        throw new Error(
          "未选定有效的游戏音频进程，请重新选择目标进程或改为静音（已禁止自动回退到系统音频）"
        );
      }
      audio = { kind: "ProcessTree", pid: selectedAudioPid };
    } else if (audioKind === "disabled") {
      audio = { kind: "Disabled" };
    } else {
      audio = { kind: "SystemLoopback" };
    }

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

  const handleSelectQuality = (next: QualityPreset) => {
    setQuality(next);
    const preset = QUALITY_PRESETS.find((p) => p.value === next);
    if (preset) {
      setBitrateKbps(preset.defaultBitrateKbps);
    }
  };

  const handleStartHost = async () => {
    let config: HostConfig;
    try {
      config = buildHostConfig();
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      setBanner({ kind: "error", text: msg });
      return;
    }
    setBusy(true);
    setBanner(null);
    try {
      const snap = await invoke<HostStatusSnapshot>("host_start", { config });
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
      setBanner({
        kind: "info",
        text: "已导入回执码，正在持续发起 P2P 打洞（有效窗口 90 秒），请通知好友点击开始连接",
      });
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

  const handleJoinSmart = async (rawInvite?: string) => {
    const hostToken = (rawInvite ?? hostTokenInput).trim();
    if (!hostToken) return;
    setBusy(true);
    setBanner(null);
    setConnectProgress({ stage: "direct", message: "正在尝试快速直连…" });
    try {
      const snap = await invoke<GuestStatusSnapshot>("guest_join_smart", {
        hostToken,
        config: buildGuestConfig(),
      });
      setGuestStatus(snap);
      setStunPrep(null);
      setClipboardTokenHint(null);
    } catch (e) {
      setBanner({ kind: "error", text: `加入房间失败: ${String(e)}` });
    } finally {
      setConnectProgress(null);
      setBusy(false);
    }
  };

  const handleSaveRelaySettings = async (enabled: boolean, customPeers: string[]) => {
    try {
      const next = await invoke<RelayStatusSnapshot>("save_relay_settings", {
        enabled,
        customPeers,
      });
      setRelayStatus(next);
      setBanner({
        kind: "info",
        text: enabled
          ? next.custom_peers.length > 0
            ? `已保存 ${next.custom_peers.length} 个自定义加速节点（重启房间/重连生效）`
            : "已开启内置免驱动备用通道（重启房间/重连生效）"
          : "已关闭备用加速通道（仅使用局域网与纯直连）",
      });
    } catch (e) {
      setBanner({ kind: "error", text: `保存备用通道设置失败: ${String(e)}` });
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
    } catch (e) {
      setBanner({ kind: "error", text: `断开连接异常: ${String(e)}` });
    } finally {
      setGuestStatus(null);
      setStunPrep(null);
      setConnectProgress(null);
      setBusy(false);
    }
  };

  const handleResetKeymap = () => {
    setListeningKey(null);
    setKeymap(DEFAULT_KEYMAP);
    if (isTauriRuntime()) {
      void invoke("save_keymap", { map: DEFAULT_KEYMAP });
      if (guestStatus?.connected) {
        void invoke("guest_set_keyboard_gamepad", {
          enabled: useKeyboardGamepad,
          map: DEFAULT_KEYMAP,
        });
      }
    }
    setBanner({ kind: "info", text: "已恢复默认键位并保存" });
  };

  const handleSelectImageFile = async (file: File) => {
    try {
      await saveBackgroundImageBlob(file);
      replaceCustomImageUrl(URL.createObjectURL(file));
      setBgConfig((cur) => ({ ...cur, mode: "image" }));
      setBanner({ kind: "info", text: `已更换背景图片: ${file.name}` });
    } catch (e) {
      setBanner({ kind: "error", text: `保存背景图片失败: ${String(e)}` });
    }
  };

  const handleClearCustomImage = async () => {
    await clearBackgroundImageBlob();
    replaceCustomImageUrl(null);
    setBgConfig((cur) => ({ ...cur, mode: "default" }));
    setBanner({ kind: "info", text: "已清除自定义背景图片" });
  };

  const handleResetBackground = () => {
    setBgConfig(DEFAULT_BACKGROUND_CONFIG);
    setBanner({ kind: "info", text: "已恢复默认背景" });
  };

  const backdropMediaStyle = buildBackdropMediaStyle(bgConfig, resolvedTheme, customImageUrl);
  const hasCustomBg = backdropMediaStyle !== null;

  const showUpdateStrip =
    Boolean(updateInfo?.has_update) && dismissedUpdateTag !== updateInfo?.tag_name;

  const hasAlerts =
    showUpdateStrip ||
    (showVigemGuide && diag && !diag.vigem.installed) ||
    (banner !== null && banner.kind !== "info") ||
    clipboardTokenHint !== null;

  return (
    <div
      className={`app-frame ${isMaximized ? "maximized" : ""} ${hasCustomBg ? "has-custom-bg" : ""}`}
    >
      {hasCustomBg && (
        <div className="app-backdrop" aria-hidden="true">
          <div className="app-backdrop-media" style={backdropMediaStyle} />
          <div className="app-backdrop-scrim" style={{ opacity: bgConfig.scrimOpacity / 100 }} />
        </div>
      )}
      <ConsoleRail
        tab={tab}
        onSelectTab={handleSelectTab}
        hostStatus={hostStatus}
        guestStatus={guestStatus}
        appVersion={appVersion}
        hasUpdate={Boolean(updateInfo?.has_update)}
        busy={busy}
        onPanicRevoke={() => void invoke("host_panic_revoke")}
        onDisconnectGuest={() => void handleDisconnectGuest()}
      />

      <div className="main-pane">
        <TitleBar
          diag={diag}
          refreshing={refreshingDiag}
          onRefresh={() => void loadDiagnostics(false)}
          onToggleVigemGuide={() => setShowVigemGuide((v) => !v)}
          themePref={themePref}
          onCycleTheme={() => setThemePref((cur) => nextThemePreference(cur))}
          isMaximized={isMaximized}
          onMaximizedChange={setIsMaximized}
        />

        {hasAlerts && (
          <div className="alert-stack">
            {showUpdateStrip && updateInfo && (
              <div className="alert-strip">
                <span className="alert-strip-msg">
                  <Download size={15} color="var(--accent)" />
                  <span>
                    发现新版本 <strong>v{updateInfo.latest_version}</strong>（当前 v{appVersion}）
                    {downloadingUpdate && downloadProgress
                      ? ` · ${downloadProgress.message}${
                          downloadProgress.percent !== null
                            ? ` (${downloadProgress.percent.toFixed(0)}%)`
                            : ""
                        }`
                      : "，可直接一键下载并启动安装"}
                  </span>
                </span>
                <div className="row">
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    disabled={downloadingUpdate}
                    onClick={() => void handleInstallUpdate()}
                  >
                    <Download size={12} />
                    {downloadingUpdate ? "下载中..." : "立即更新"}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => handleSelectTab("settings")}
                  >
                    查看详情
                  </button>
                  {!downloadingUpdate && (
                    <button
                      type="button"
                      className="btn btn-ghost btn-sm"
                      onClick={() => setDismissedUpdateTag(updateInfo.tag_name)}
                    >
                      稍后
                    </button>
                  )}
                </div>
              </div>
            )}

            {showVigemGuide && diag && !diag.vigem.installed && (
              <div className="alert-strip warn">
                <span className="alert-strip-msg">
                  <AlertTriangle size={15} />
                  <span>
                    <strong>需要安装 ViGEmBus 虚拟手柄驱动</strong>：房主端依赖开源 ViGEmBus 为好友模拟
                    P1～P4 Xbox 360 手柄。安装后点击右上角刷新按钮即可。
                  </span>
                </span>
                <div className="row">
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void invoke("open_vigem_releases")}
                  >
                    打开下载页
                  </button>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => setShowVigemGuide(false)}
                  >
                    收起
                  </button>
                </div>
              </div>
            )}

            {banner && banner.kind !== "info" && (
              <div className={`alert-strip ${banner.kind}`}>
                <span className="alert-strip-msg">
                  {banner.kind === "error" ? <AlertTriangle size={15} /> : <Info size={15} />}
                  <span>{banner.text}</span>
                </span>
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  onClick={() => setBanner(null)}
                  aria-label="关闭通知"
                >
                  <X size={13} />
                </button>
              </div>
            )}

            {clipboardTokenHint && (
              <div className="alert-strip">
                <span className="alert-strip-msg">
                  <Clipboard size={15} color="var(--accent)" />
                  <span>
                    检测到剪贴板中有{" "}
                    <strong>
                      {clipboardTokenHint.startsWith("RM1:H:")
                        ? "房主邀请码 (RM1:H:)"
                        : "好友回执码 (RM1:G:)"}
                    </strong>
                  </span>
                </span>
                <div className="row">
                  {clipboardTokenHint.startsWith("RM1:H:") ? (
                    <>
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={busy}
                        onClick={() => {
                          handleSelectTab("guest");
                          setHostTokenInput(clipboardTokenHint);
                          void handleJoinSmart(clipboardTokenHint);
                        }}
                      >
                        一键加入房间
                      </button>
                      <button
                        type="button"
                        className="btn btn-sm"
                        disabled={busy}
                        onClick={() => {
                          handleSelectTab("guest");
                          setHostTokenInput(clipboardTokenHint);
                          void handlePrepareStun(clipboardTokenHint);
                        }}
                      >
                        生成回执码
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-active btn-sm"
                      disabled={!hostStatus?.running}
                      onClick={() => {
                        handleSelectTab("host");
                        setAnswerInput(clipboardTokenHint);
                        void handleAcceptAnswer(clipboardTokenHint);
                      }}
                    >
                      导入回执并打洞
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => setClipboardTokenHint(null)}
                  >
                    忽略
                  </button>
                </div>
              </div>
            )}
          </div>
        )}

        {tab === "host" && (
          <HostView
            diag={diag}
            busy={busy}
            hostStatus={hostStatus}
            relayStatus={relayStatus}
            roomName={roomName}
            setRoomName={setRoomName}
            hostPin={hostPin}
            setHostPin={setHostPin}
            captureKind={captureKind}
            setCaptureKind={setCaptureKind}
            selectedMonitor={selectedMonitor}
            setSelectedMonitor={setSelectedMonitor}
            selectedWindowHwnd={selectedWindowHwnd}
            setSelectedWindowHwnd={setSelectedWindowHwnd}
            audioKind={audioKind}
            setAudioKind={setAudioKind}
            selectedAudioPid={selectedAudioPid}
            setSelectedAudioPid={setSelectedAudioPid}
            quality={quality}
            onSelectQuality={handleSelectQuality}
            bitrateKbps={bitrateKbps}
            setBitrateKbps={setBitrateKbps}
            hostOccupiesP1={hostOccupiesP1}
            setHostOccupiesP1={setHostOccupiesP1}
            enableFec={enableFec}
            setEnableFec={setEnableFec}
            enableAimd={enableAimd}
            setEnableAimd={setEnableAimd}
            answerInput={answerInput}
            setAnswerInput={setAnswerInput}
            onStartHost={() => void handleStartHost()}
            onStopHost={() => void handleStopHost()}
            onCreateInvite={() => void handleCreateInvite()}
            onAcceptAnswer={() => void handleAcceptAnswer()}
            onCopyText={(text, label) => void copyText(text, label)}
            onSetAudioMuted={(muted) => void invoke("host_set_audio_muted", { muted })}
            onPanicRevoke={() => void invoke("host_panic_revoke")}
            onSwitchAudioSystem={() =>
              void invoke("host_switch_audio", { audio: { kind: "SystemLoopback" } })
            }
            onSetHostP1={(occupies) => void invoke("host_set_p1", { occupies })}
            onSetPermissions={(sessionId, allowKeyboard, allowMouse) =>
              void invoke("host_set_permissions", { sessionId, allowKeyboard, allowMouse })
            }
            onReassignSeat={(sessionId, seat: SeatId) =>
              void invoke("host_reassign_seat", { sessionId, seat })
            }
            onKickGuest={(sessionId) => void invoke("host_kick_guest", { sessionId })}
          />
        )}

        {tab === "guest" && (
          <GuestView
            diag={diag}
            busy={busy}
            guestStatus={guestStatus}
            relayStatus={relayStatus}
            connectProgress={connectProgress}
            guestNickname={guestNickname}
            setGuestNickname={setGuestNickname}
            guestPin={guestPin}
            setGuestPin={setGuestPin}
            useKeyboardGamepad={useKeyboardGamepad}
            setUseKeyboardGamepad={setUseKeyboardGamepad}
            selectedXInput={selectedXInput}
            setSelectedXInput={setSelectedXInput}
            lanRooms={lanRooms}
            scanningLan={scanningLan}
            directAddr={directAddr}
            setDirectAddr={setDirectAddr}
            hostTokenInput={hostTokenInput}
            setHostTokenInput={setHostTokenInput}
            stunPrep={stunPrep}
            onScanLan={() => void handleScanLan()}
            onJoinDirect={(addr) => void handleJoinDirect(addr)}
            onJoinSmart={(raw) => void handleJoinSmart(raw)}
            onPrepareStun={() => void handlePrepareStun()}
            onConnectStun={() => void handleConnectStun()}
            onDisconnect={() => void handleDisconnectGuest()}
            onToggleKeyboardGamepad={(next) => {
              setUseKeyboardGamepad(next);
              void invoke("guest_set_keyboard_gamepad", { enabled: next, map: keymap });
            }}
            onTogglePointerLock={(locked) => void invoke("guest_set_pointer_lock", { locked })}
            onCopyText={(text, label) => void copyText(text, label)}
            onOpenKeymap={() => handleSelectTab("keymap")}
          />
        )}

        {tab === "keymap" && (
          <KeymapStudio
            keymap={keymap}
            listeningKey={listeningKey}
            onSelectListeningKey={setListeningKey}
            onResetDefault={handleResetKeymap}
          />
        )}

        {tab === "settings" && (
          <SettingsView
            themePref={themePref}
            resolvedTheme={resolvedTheme}
            onChangeTheme={setThemePref}
            bgConfig={bgConfig}
            onChangeBgConfig={setBgConfig}
            customImageUrl={customImageUrl}
            onSelectImageFile={(file) => void handleSelectImageFile(file)}
            onClearCustomImage={() => void handleClearCustomImage()}
            onResetBackground={handleResetBackground}
            appVersion={appVersion}
            updateInfo={updateInfo}
            checkingUpdate={checkingUpdate}
            updateError={updateError}
            downloadingUpdate={downloadingUpdate}
            downloadProgress={downloadProgress}
            onCheckUpdate={() => void handleCheckUpdate(false)}
            onInstallUpdate={() => void handleInstallUpdate()}
            onOpenReleasePage={(url) => void handleOpenReleasePage(url)}
            relayStatus={relayStatus}
            onSaveRelaySettings={(enabled, peers) => void handleSaveRelaySettings(enabled, peers)}
            onOpenEasytierRepo={() => void invoke("open_easytier_repo")}
          />
        )}

        {banner && banner.kind === "info" && (
          <div className="toast-float" role="status" aria-live="polite">
            <Check size={14} color="var(--green)" />
            <span>{banner.text}</span>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={() => setBanner(null)}
              aria-label="关闭提示"
            >
              <X size={12} />
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
