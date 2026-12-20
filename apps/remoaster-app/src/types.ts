export type SeatId = "Seat1" | "Seat2" | "Seat3" | "Seat4";

export type NatType = "Unknown" | "OpenInternet" | "Cone" | "Symmetric";

export type NetPathKind = "Lan" | "VirtualLan" | "DirectIpv6" | "DirectIpv4" | "StunPunched" | "Relay";

export type QualityPreset = "P720Fps30" | "P720Fps60" | "P720Fps120" | "P1080Fps60";

export type AudioMuteReason = "Active" | "ProcessExited" | "ManualMute" | "UnsupportedOsFallback";

export interface VigemDriverStatus {
  installed: boolean;
  message: string;
  download_url: string;
}

export interface EncoderInfo {
  name: string;
  mode: "D3D11ZeroCopyHw" | "CpuStagingHw" | "SoftwareMft";
}

export interface MonitorInfo {
  index: number;
  name: string;
  left: number;
  top: number;
  width: number;
  height: number;
  adapter_index: number;
  output_index: number;
  adapter_desc: string;
  is_primary: boolean;
  is_virtual_display: boolean;
}

export interface WindowInfo {
  hwnd: number;
  pid: number;
  title: string;
  exe_name: string;
  width: number;
  height: number;
}

export interface ProcessInfo {
  pid: number;
  name: string;
}

export interface CandidateAddr {
  kind: "Lan" | "VirtualLan" | "PublicIpv6" | "StunMapped" | "Direct";
  addr: string;
}

export interface AnnotatedLocalAddr {
  addr: string;
  kind: "Lan" | "VirtualLan" | "PublicIpv6" | "StunMapped" | "Direct";
  interface_name: string;
  label: string;
  hint: string;
  recommended: boolean;
  is_virtual_noise: boolean;
}

export interface EnvironmentDiagnostics {
  vigem: VigemDriverStatus;
  encoder: EncoderInfo | null;
  encoder_error: string | null;
  monitors: MonitorInfo[];
  windows: WindowInfo[];
  processes: ProcessInfo[];
  xinput_indices: number[];
  default_stun_servers: string[];
}

export type CaptureSourceConfig =
  | { kind: "Monitor"; monitor_index: number }
  | { kind: "Window"; hwnd: number; pid: number }
  | { kind: "HeadlessSynthetic" };

export type AudioSourceConfig =
  | { kind: "SystemLoopback" }
  | { kind: "ProcessTree"; pid: number }
  | { kind: "Disabled" };

export interface HostConfig {
  room_name: string;
  port: number | null;
  pin: string | null;
  capture: CaptureSourceConfig;
  audio: AudioSourceConfig;
  quality: QualityPreset;
  bitrate_kbps: number;
  host_occupies_p1: boolean;
  enable_fec: boolean;
  enable_aimd: boolean;
  stun_servers: string[];
}

export interface SeatSnapshot {
  seat: SeatId;
  occupied_by_host: boolean;
  guest_session_id: number | null;
  guest_nickname: string | null;
  allow_keyboard: boolean;
  allow_mouse: boolean;
  rtt_ms: number;
  jitter_ms: number;
  loss_pct: number;
  path_kind: NetPathKind | null;
}

export interface HostStatusSnapshot {
  running: boolean;
  room_name: string;
  listen_v4_port: number;
  listen_v6_port: number | null;
  local_addrs: CandidateAddr[];
  annotated_addrs?: AnnotatedLocalAddr[];
  requires_pin: boolean;
  encoder: EncoderInfo | null;
  vigem: VigemDriverStatus;
  audio_muted: boolean;
  audio_mute_reason: AudioMuteReason;
  seats: SeatSnapshot[];
  invite_token: string | null;
  nat_type: NatType | null;
  current_bitrate_kbps: number;
  fps: number;
}

export interface KeyboardGamepadMap {
  ls_up: number;
  ls_down: number;
  ls_left: number;
  ls_right: number;
  rs_up: number;
  rs_down: number;
  rs_left: number;
  rs_right: number;
  dpad_up: number;
  dpad_down: number;
  dpad_left: number;
  dpad_right: number;
  btn_a: number;
  btn_b: number;
  btn_x: number;
  btn_y: number;
  btn_lb: number;
  btn_rb: number;
  btn_lt: number;
  btn_rt: number;
  btn_start: number;
  btn_back: number;
}

export interface GuestJoinConfig {
  nickname: string;
  pin: string | null;
  selected_xinput_index: number | null;
  keyboard_gamepad_enabled: boolean;
  keymap: KeyboardGamepadMap;
  headless: boolean;
}

export interface StunJoinPrepResult {
  answer_token: string;
  host_nat_type: NatType;
  guest_nat_type: NatType;
  both_symmetric_warning: boolean;
  requires_pin: boolean;
}

export interface GuestStatusSnapshot {
  connected: boolean;
  room_name: string;
  seat: SeatId | null;
  allow_keyboard: boolean;
  allow_mouse: boolean;
  pointer_locked: boolean;
  keyboard_gamepad_enabled: boolean;
  path_kind: NetPathKind | null;
  rtt_ms: number;
  jitter_ms: number;
  loss_pct: number;
  decode_ms: number;
  fps: number;
  audio_muted: boolean;
  audio_mute_reason: AudioMuteReason;
  encoder_backend: string;
}

export interface LanRoomInfo {
  addr: string;
  room_name: string;
  host_name: string;
  requires_pin: boolean;
  occupied_seats: number;
  max_seats: number;
}

export type SessionEvent =
  | { event: "HostUpdated"; payload: HostStatusSnapshot }
  | { event: "GuestUpdated"; payload: GuestStatusSnapshot }
  | { event: "Alert"; payload: string }
  | { event: "PanicRevoked" }
  | { event: "Error"; payload: string };

export interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  tag_name: string;
  has_update: boolean;
  release_name: string;
  release_notes: string;
  published_at: string | null;
  release_url: string;
  installer_name: string | null;
  installer_url: string | null;
  installer_size: number | null;
  portable_url: string | null;
}

export interface UpdateDownloadProgress {
  stage: string;
  downloaded_bytes: number;
  total_bytes: number | null;
  percent: number | null;
  message: string;
}

export interface RelayStatusSnapshot {
  available: boolean;
  enabled: boolean;
  host_active: boolean;
  host_message: string;
  guest_active: boolean;
  default_peers: string[];
  custom_peers: string[];
  active_peer_count: number;
}

export interface ConnectProgressEvent {
  stage: string;
  message: string;
}
