import { NatType, NetPathKind, QualityPreset, SeatId } from "./types";

/** Detects whether the frontend is hosted inside a live Tauri WebView runtime. */
export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const SEAT_OPTIONS: SeatId[] = ["Seat1", "Seat2", "Seat3", "Seat4"];

export const SEAT_LABEL: Record<SeatId, string> = {
  Seat1: "P1",
  Seat2: "P2",
  Seat3: "P3",
  Seat4: "P4",
};

export const SEAT_COLOR: Record<SeatId, string> = {
  Seat1: "#EA5A36",
  Seat2: "#38BDF8",
  Seat3: "#34D399",
  Seat4: "#A78BFA",
};

export const NAT_LABEL: Record<NatType, string> = {
  Unknown: "未知 / 离线",
  OpenInternet: "公网直通",
  Cone: "锥形 NAT（可穿透）",
  Symmetric: "对称型 NAT4（难度较高）",
};

export const PATH_LABEL: Record<NetPathKind, string> = {
  Lan: "局域网直连",
  VirtualLan: "虚拟局域网",
  DirectIpv6: "IPv6 直连",
  DirectIpv4: "IPv4 直连",
  StunPunched: "STUN P2P 直连",
  Relay: "备用加速通道",
};

export const QUALITY_PRESETS: Array<{
  value: QualityPreset;
  label: string;
  shortLabel: string;
  defaultBitrateKbps: number;
}> = [
  {
    value: "P720Fps30",
    label: "720p 30帧 · 流畅",
    shortLabel: "720p 30帧",
    defaultBitrateKbps: 3500,
  },
  {
    value: "P720Fps60",
    label: "720p 60帧 · 推荐",
    shortLabel: "720p 60帧",
    defaultBitrateKbps: 6000,
  },
  {
    value: "P720Fps120",
    label: "720p 120帧 · 高刷",
    shortLabel: "720p 120帧",
    defaultBitrateKbps: 10000,
  },
  {
    value: "P1080Fps60",
    label: "1080p 60帧 · 高清",
    shortLabel: "1080p 60帧",
    defaultBitrateKbps: 12000,
  },
];
