mod relay;
mod updater;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use relay::{
    ConnectProgressEvent, RelayConfig, RelayProcessGuard, RelayStatusSnapshot,
    DEFAULT_PUBLIC_RELAY_PEERS, effective_peers, load_relay_config, resolve_easytier_exe,
    save_relay_config, start_guest_relay, start_host_relay,
};
use updater::{
    RELEASES_PAGE_URL, UpdateCheckResult, check_for_updates_blocking, current_app_version,
    download_installer_blocking,
};
use remoaster_input::{
    KeyboardGamepadMap, VigemDriverStatus, enumerate_connected_xinput_indices, probe_vigem_driver,
};
use remoaster_media::{
    EncoderInfo, MonitorInfo, ProcessInfo, WindowInfo, enumerate_capturable_windows,
    enumerate_monitors, enumerate_running_processes, probe_host_encoder,
};
use remoaster_net::{DEFAULT_STUN_SERVERS, NetError, PeerKeypair, PreparedStunJoin};
use remoaster_proto::{CandidateKind, ConnectToken, NetPathKind, SeatId, TokenRole};
use remoaster_session::{
    AudioSourceConfig, GuestJoinConfig, GuestSessionHandle, GuestStatusSnapshot, HostConfig,
    HostSessionHandle, HostStatusSnapshot, LanRoomInfo, SessionError, SessionEvent,
    StunJoinPrepResult, discover_lan_rooms, prepare_guest_stun_join_with_keypair,
    start_guest_direct_with_keypair, start_guest_direct_with_options, start_guest_with_prepared,
    start_host_session, validate_host_config,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentDiagnostics {
    pub vigem: VigemDriverStatus,
    pub encoder: Option<EncoderInfo>,
    pub encoder_error: Option<String>,
    pub monitors: Vec<MonitorInfo>,
    pub windows: Vec<WindowInfo>,
    pub processes: Vec<ProcessInfo>,
    pub xinput_indices: Vec<u32>,
    pub default_stun_servers: Vec<String>,
}

pub struct AppState {
    host: Arc<Mutex<Option<HostSessionHandle>>>,
    guest: Arc<Mutex<Option<GuestSessionHandle>>>,
    relay_host: Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_guest: Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_host_message: Arc<Mutex<String>>,
    relay_config: Arc<Mutex<RelayConfig>>,
    prepared_stun: Arc<Mutex<Option<PreparedStunJoin>>>,
    cached_encoder: Arc<Mutex<Option<Result<EncoderInfo, String>>>>,
    guest_keypair: PeerKeypair,
    ui_tx: mpsc::UnboundedSender<SessionEvent>,
}

impl AppState {
    fn new(ui_tx: mpsc::UnboundedSender<SessionEvent>) -> Self {
        let guest_keypair = PeerKeypair::generate().expect("failed to generate guest keypair");
        Self {
            host: Arc::new(Mutex::new(None)),
            guest: Arc::new(Mutex::new(None)),
            relay_host: Arc::new(Mutex::new(None)),
            relay_guest: Arc::new(Mutex::new(None)),
            relay_host_message: Arc::new(Mutex::new("未启用".into())),
            relay_config: Arc::new(Mutex::new(RelayConfig::default())),
            prepared_stun: Arc::new(Mutex::new(None)),
            cached_encoder: Arc::new(Mutex::new(None)),
            guest_keypair,
            ui_tx,
        }
    }
}

fn build_relay_status(
    app: Option<&AppHandle>,
    relay_host: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_guest: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_host_message: &Arc<Mutex<String>>,
    relay_config: &Arc<Mutex<RelayConfig>>,
) -> RelayStatusSnapshot {
    let available = resolve_easytier_exe(app).is_some();
    let cfg = relay_config.lock().clone();
    let host_active = relay_host
        .lock()
        .as_mut()
        .is_some_and(RelayProcessGuard::is_running);
    let guest_active = relay_guest
        .lock()
        .as_mut()
        .is_some_and(RelayProcessGuard::is_running);
    let host_message = relay_host_message.lock().clone();
    let active_peer_count = effective_peers(&cfg).len();
    RelayStatusSnapshot {
        available,
        enabled: cfg.enabled,
        host_active,
        host_message,
        guest_active,
        default_peers: DEFAULT_PUBLIC_RELAY_PEERS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        custom_peers: cfg.custom_peers,
        active_peer_count,
    }
}

async fn cleanup_guest_relay_on_disconnect(
    app: Option<&AppHandle>,
    relay_host: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_guest: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_host_message: &Arc<Mutex<String>>,
    relay_config: &Arc<Mutex<RelayConfig>>,
) -> Option<RelayStatusSnapshot> {
    // Take and release the mutex guard BEFORE stopping the sidecar or calling build_relay_status,
    // avoiding a same-thread re-entrant Mutex deadlock when build_relay_status locks relay_guest.
    let guard = relay_guest.lock().take()?;
    stop_relay_guard_async(guard).await;
    Some(build_relay_status(
        app,
        relay_host,
        relay_guest,
        relay_host_message,
        relay_config,
    ))
}

fn emit_relay_status(app: &AppHandle, state: &AppState) {
    let snap = build_relay_status(
        Some(app),
        &state.relay_host,
        &state.relay_guest,
        &state.relay_host_message,
        &state.relay_config,
    );
    let _ = app.emit("relay-status", &snap);
}

async fn stop_relay_guard_async(mut guard: RelayProcessGuard) {
    let _ = tokio::time::timeout(
        Duration::from_millis(1200),
        tokio::task::spawn_blocking(move || {
            guard.stop();
        }),
    )
    .await;
}

fn stop_relay_guards(
    relay_host: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_guest: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_host_message: &Arc<Mutex<String>>,
) {
    let host_guard = relay_host.lock().take();
    if let Some(mut g) = host_guard {
        g.stop();
    }
    let guest_guard = relay_guest.lock().take();
    if let Some(mut g) = guest_guard {
        g.stop();
    }
    *relay_host_message.lock() = "未启用".into();
}

async fn stop_relay_guards_async(
    relay_host: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_guest: &Arc<Mutex<Option<RelayProcessGuard>>>,
    relay_host_message: &Arc<Mutex<String>>,
) {
    let host_guard = relay_host.lock().take();
    if let Some(g) = host_guard {
        stop_relay_guard_async(g).await;
    }
    let guest_guard = relay_guest.lock().take();
    if let Some(g) = guest_guard {
        stop_relay_guard_async(g).await;
    }
    *relay_host_message.lock() = "未启用".into();
}

fn parse_direct_addr(addr_str: &str) -> Result<SocketAddr, String> {
    let trimmed = addr_str.trim();
    if let Ok(sa) = trimmed.parse::<SocketAddr>() {
        Ok(sa)
    } else if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        Ok(SocketAddr::new(ip, remoaster_proto::DEFAULT_STREAM_PORT))
    } else {
        Err(format!(
            "无效的直连地址格式: {trimmed}（示例: 192.168.1.50:47891 或 [240e:...]:47891）"
        ))
    }
}

fn keymap_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("keymap.json"))
}

#[tauri::command]
async fn get_environment_diagnostics(
    state: State<'_, AppState>,
    include_encoder_probe: bool,
) -> Result<EnvironmentDiagnostics, String> {
    let cached_enc = state.cached_encoder.clone();
    tokio::task::spawn_blocking(move || {
        let vigem = probe_vigem_driver();
        let monitors = enumerate_monitors().unwrap_or_default();
        let windows = enumerate_capturable_windows();
        let processes = enumerate_running_processes();
        let xinput_indices = enumerate_connected_xinput_indices();

        let (encoder, encoder_error) = if include_encoder_probe {
            let mut guard = cached_enc.lock();
            if guard.is_none() {
                let res = probe_host_encoder(1280, 720, 60, 6000).map_err(|e| e.to_string());
                *guard = Some(res);
            }
            match guard.as_ref().unwrap() {
                Ok(info) => (Some(info.clone()), None),
                Err(err) => (None, Some(err.clone())),
            }
        } else {
            match cached_enc.lock().as_ref() {
                Some(Ok(info)) => (Some(info.clone()), None),
                Some(Err(err)) => (None, Some(err.clone())),
                None => (None, None),
            }
        };

        EnvironmentDiagnostics {
            vigem,
            encoder,
            encoder_error,
            monitors,
            windows,
            processes,
            xinput_indices,
            default_stun_servers: DEFAULT_STUN_SERVERS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

async fn stop_active_sessions(state: &AppState) {
    let prev_host = state.host.lock().take();
    if let Some(h) = prev_host {
        h.stop().await;
    }
    let prev_guest = state.guest.lock().take();
    if let Some(g) = prev_guest {
        g.disconnect().await;
    }
    stop_relay_guards_async(&state.relay_host, &state.relay_guest, &state.relay_host_message).await;
}

async fn host_start_inner(
    state: &AppState,
    config: HostConfig,
) -> Result<HostStatusSnapshot, String> {
    validate_host_config(&config).map_err(|e| e.to_string())?;
    stop_active_sessions(state).await;

    let handle = start_host_session(config, state.ui_tx.clone()).map_err(|e| e.to_string())?;
    let snap = handle.snapshot();
    *state.host.lock() = Some(handle);
    Ok(snap)
}

#[tauri::command]
async fn host_start(
    app: AppHandle,
    state: State<'_, AppState>,
    config: HostConfig,
) -> Result<HostStatusSnapshot, String> {
    let snap = host_start_inner(&state, config).await?;

    // Automatically generate the shareable room code and start the driverless backup channel
    // so ordinary users don't have to click extra buttons or configure port forwarding.
    let host_handle = state.host.lock().clone();
    if let Some(handle) = host_handle {
        let room_salt = handle.room_salt();
        let host_pubkey = handle.host_pubkey();
        let relay_cfg = state.relay_config.lock().clone();
        let relay_host = Arc::clone(&state.relay_host);
        let relay_guest = Arc::clone(&state.relay_guest);
        let relay_host_message = Arc::clone(&state.relay_host_message);
        let relay_config = Arc::clone(&state.relay_config);
        let host_slot = Arc::clone(&state.host);
        let app_bg = app.clone();

        if relay_cfg.enabled {
            *relay_host_message.lock() = "正在开启备用通道…".into();
        } else {
            *relay_host_message.lock() = "已在设置中关闭".into();
        }
        emit_relay_status(&app, &state);

        tauri::async_runtime::spawn(async move {
            let _ = handle.create_invite_token().await;
            if !relay_cfg.enabled {
                return;
            }
            let app_for_spawn = app_bg.clone();
            let res = tokio::task::spawn_blocking(move || {
                start_host_relay(Some(&app_for_spawn), &room_salt, &host_pubkey, &relay_cfg)
            })
            .await;

            // Ensure the host room wasn't stopped while the relay process was starting
            let still_running = host_slot
                .lock()
                .as_ref()
                .is_some_and(|cur| cur.room_salt() == room_salt);
            if !still_running {
                if let Ok(Ok(mut guard)) = res {
                    guard.stop();
                }
                return;
            }

            match res {
                Ok(Ok(guard)) => {
                    *relay_host.lock() = Some(guard);
                    *relay_host_message.lock() = "备用通道已就绪（热点/跨省可用）".into();
                }
                Ok(Err(err)) => {
                    *relay_host_message.lock() = format!("备用通道未启动：{err}");
                }
                Err(err) => {
                    *relay_host_message.lock() = format!("备用通道启动异常：{err}");
                }
            }
            let st = build_relay_status(
                Some(&app_bg),
                &relay_host,
                &relay_guest,
                &relay_host_message,
                &relay_config,
            );
            let _ = app_bg.emit("relay-status", &st);
        });
    }

    Ok(snap)
}

#[tauri::command]
async fn host_stop(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let prev = state.host.lock().take();
    if let Some(h) = prev {
        h.stop().await;
    }
    let relay_guard = state.relay_host.lock().take();
    if let Some(g) = relay_guard {
        stop_relay_guard_async(g).await;
    }
    *state.relay_host_message.lock() = "未启用".into();
    emit_relay_status(&app, &state);
    Ok(())
}

#[tauri::command]
async fn host_create_invite(state: State<'_, AppState>) -> Result<HostStatusSnapshot, String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "请先创建并启动房主房间".to_string())?;
    handle
        .create_invite_token()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn host_accept_answer(state: State<'_, AppState>, token: String) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "请先创建并启动房主房间".to_string())?;
    handle
        .accept_answer_token(token)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn host_set_permissions(
    state: State<'_, AppState>,
    session_id: u32,
    allow_keyboard: bool,
    allow_mouse: bool,
) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.set_permissions(session_id, allow_keyboard, allow_mouse);
    Ok(())
}

#[tauri::command]
fn host_reassign_seat(
    state: State<'_, AppState>,
    session_id: u32,
    seat: SeatId,
) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.reassign_seat(session_id, seat);
    Ok(())
}

#[tauri::command]
fn host_kick_guest(state: State<'_, AppState>, session_id: u32) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.kick_guest(session_id);
    Ok(())
}

#[tauri::command]
fn host_panic_revoke(state: State<'_, AppState>) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.panic_revoke();
    Ok(())
}

#[tauri::command]
fn host_set_p1(state: State<'_, AppState>, occupies: bool) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.set_host_occupies_p1(occupies);
    Ok(())
}

#[tauri::command]
fn host_set_audio_muted(state: State<'_, AppState>, muted: bool) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.set_audio_muted(muted);
    Ok(())
}

#[tauri::command]
fn host_switch_audio(state: State<'_, AppState>, audio: AudioSourceConfig) -> Result<(), String> {
    let handle = state
        .host
        .lock()
        .clone()
        .ok_or_else(|| "房间未启动".to_string())?;
    handle.switch_audio_source(audio);
    Ok(())
}

#[tauri::command]
async fn guest_scan_lan(scan_ms: Option<u64>) -> Result<Vec<LanRoomInfo>, String> {
    discover_lan_rooms(scan_ms.unwrap_or(1300))
        .await
        .map_err(|e| e.to_string())
}

async fn guest_join_direct_inner(
    state: &AppState,
    addr_str: String,
    config: GuestJoinConfig,
) -> Result<GuestStatusSnapshot, String> {
    // Validate and parse address BEFORE stopping any active host/guest session.
    let addr = parse_direct_addr(&addr_str)?;
    stop_active_sessions(state).await;

    let handle = start_guest_direct_with_keypair(
        vec![addr],
        config,
        state.ui_tx.clone(),
        state.guest_keypair.clone(),
    )
    .await
    .map_err(|e| e.to_string())?;
    let snap = handle.snapshot();
    *state.guest.lock() = Some(handle);
    Ok(snap)
}

#[tauri::command]
async fn guest_join_direct(
    state: State<'_, AppState>,
    addr_str: String,
    config: GuestJoinConfig,
) -> Result<GuestStatusSnapshot, String> {
    guest_join_direct_inner(&state, addr_str, config).await
}

fn friendly_connect_error(err: &SessionError) -> String {
    match err {
        SessionError::Net(NetError::AuthRejected { reason, detail }) => match reason {
            remoaster_proto::RejectReason::PinRequired => "房主设置了房间密码，请输入 4 位密码后再加入".into(),
            remoaster_proto::RejectReason::InvalidPin => "房间密码不正确，请核对 4 位密码".into(),
            remoaster_proto::RejectReason::RoomFull => "房间已满（最多支持 3 位好友同时加入）".into(),
            remoaster_proto::RejectReason::VersionMismatch => format!("双方软件版本不一致，请更新到同一版本（{detail}）"),
            remoaster_proto::RejectReason::BadPubkey => "房间校验未通过，请让房主重新复制最新房间口令".into(),
        },
        SessionError::Net(NetError::PubkeyMismatch) => "房间口令校验不匹配，请让房主重新复制最新房间口令".into(),
        SessionError::Net(NetError::Timeout) => {
            "连接超时：请确认房主房间仍处于开启状态且已启用备用通道，然后重试".into()
        }
        other => other.to_string(),
    }
}

/// One-click smart join: tries fast LAN/IPv6/direct candidates first, then seamlessly starts
/// the bundled driverless EasyTier relay fallback if direct reachability fails (e.g. hotspot / NAT4).
#[tauri::command]
async fn guest_join_smart(
    app: AppHandle,
    state: State<'_, AppState>,
    host_token: String,
    config: GuestJoinConfig,
) -> Result<GuestStatusSnapshot, String> {
    let tok = ConnectToken::decode(&host_token)
        .map_err(|e| format!("房间口令格式无效，请确认完整粘贴 RM1:H: 口令（{e}）"))?;
    if tok.role != TokenRole::Host {
        return Err("请粘贴房主发来的 RM1:H: 房间口令".into());
    }

    let relay_cfg = state.relay_config.lock().clone();
    let has_relay_bin = resolve_easytier_exe(Some(&app)).is_some();

    let mut direct_cands: Vec<(u8, SocketAddr)> = tok
        .candidates
        .iter()
        .filter_map(|c| {
            let prio = match c.kind {
                CandidateKind::Lan => Some(0),
                CandidateKind::VirtualLan => Some(1),
                CandidateKind::PublicIpv6 => Some(2),
                CandidateKind::Direct => Some(3),
                CandidateKind::StunMapped => None,
            }?;
            Some((prio, c.addr))
        })
        .collect();
    direct_cands.sort_by_key(|(p, _)| *p);
    let direct_addrs: Vec<SocketAddr> = direct_cands.into_iter().map(|(_, a)| a).collect();

    if direct_addrs.is_empty() && (!relay_cfg.enabled || !has_relay_bin) {
        return Err("当前房间口令不包含直连地址，且备用加速通道未启用或缺失组件".into());
    }

    // Validate before tearing down any active session.
    stop_active_sessions(&state).await;
    emit_relay_status(&app, &state);

    // Fast direct path (LAN / VirtualLAN / Public IPv6 / Direct IPv4)
    if !direct_addrs.is_empty() {
        let _ = app.emit(
            "connect-progress",
            &ConnectProgressEvent {
                stage: "direct".into(),
                message: "正在尝试快速直连…".into(),
            },
        );
        match start_guest_direct_with_options(
            direct_addrs,
            config.clone(),
            state.ui_tx.clone(),
            state.guest_keypair.clone(),
            Some(tok.pubkey),
            None,
            Duration::from_millis(2000),
        )
        .await
        {
            Ok(handle) => {
                let snap = handle.snapshot();
                *state.guest.lock() = Some(handle);
                let _ = app.emit(
                    "connect-progress",
                    &ConnectProgressEvent {
                        stage: "connected".into(),
                        message: "已直连成功".into(),
                    },
                );
                return Ok(snap);
            }
            Err(err @ SessionError::Net(NetError::AuthRejected { .. }))
            | Err(err @ SessionError::Net(NetError::PubkeyMismatch)) => {
                return Err(friendly_connect_error(&err));
            }
            Err(_) => {
                // Fall through to bundled driverless EasyTier relay
            }
        }
    }

    if !relay_cfg.enabled {
        return Err("直连未通（可能处于手机热点或严格网络下）。请在「设置」中开启「备用加速通道」后重试，或折叠展开高级选项使用纯直连回执码。".into());
    }
    if !has_relay_bin {
        return Err("直连未通，且未检测到内置备用通道组件 (easytier-core.exe)。".into());
    }

    let _ = app.emit(
        "connect-progress",
        &ConnectProgressEvent {
            stage: "relay".into(),
            message: "直连受限，正在自动开启备用加速通道…".into(),
        },
    );

    let app_for_relay = app.clone();
    let tok_for_relay = tok.clone();
    let guest_pk = state.guest_keypair.public;
    let guard = tokio::task::spawn_blocking(move || {
        start_guest_relay(Some(&app_for_relay), &tok_for_relay, &guest_pk, &relay_cfg)
    })
    .await
    .map_err(|e| format!("启动备用通道线程失败: {e}"))??;

    let fwd_addr = guard
        .local_forward_addr
        .ok_or_else(|| "备用通道未能分配本地转发地址".to_string())?;
    *state.relay_guest.lock() = Some(guard);
    emit_relay_status(&app, &state);

    match start_guest_direct_with_options(
        vec![fwd_addr],
        config,
        state.ui_tx.clone(),
        state.guest_keypair.clone(),
        Some(tok.pubkey),
        Some(NetPathKind::Relay),
        Duration::from_secs(20),
    )
    .await
    {
        Ok(handle) => {
            let snap = handle.snapshot();
            *state.guest.lock() = Some(handle);
            let _ = app.emit(
                "connect-progress",
                &ConnectProgressEvent {
                    stage: "connected".into(),
                    message: "已通过备用加速通道连接（自动省流模式）".into(),
                },
            );
            Ok(snap)
        }
        Err(err) => {
            let rg = state.relay_guest.lock().take();
            if let Some(g) = rg {
                stop_relay_guard_async(g).await;
            }
            emit_relay_status(&app, &state);
            Err(friendly_connect_error(&err))
        }
    }
}

#[tauri::command]
fn get_relay_status(app: AppHandle, state: State<'_, AppState>) -> RelayStatusSnapshot {
    build_relay_status(
        Some(&app),
        &state.relay_host,
        &state.relay_guest,
        &state.relay_host_message,
        &state.relay_config,
    )
}

#[tauri::command]
fn save_relay_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    custom_peers: Vec<String>,
) -> Result<RelayStatusSnapshot, String> {
    let saved = save_relay_config(
        &app,
        RelayConfig {
            enabled,
            custom_peers,
        },
    )?;
    *state.relay_config.lock() = saved;
    let snap = build_relay_status(
        Some(&app),
        &state.relay_host,
        &state.relay_guest,
        &state.relay_host_message,
        &state.relay_config,
    );
    let _ = app.emit("relay-status", &snap);
    Ok(snap)
}

#[tauri::command]
fn open_easytier_repo() -> Result<(), String> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", "https://github.com/EasyTier/EasyTier"])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn guest_prepare_stun(
    state: State<'_, AppState>,
    host_token: String,
    stun_servers: Vec<String>,
) -> Result<StunJoinPrepResult, String> {
    let (prep, summary) =
        prepare_guest_stun_join_with_keypair(&host_token, &stun_servers, state.guest_keypair.clone())
            .await
            .map_err(|e| e.to_string())?;
    *state.prepared_stun.lock() = Some(prep);
    Ok(summary)
}

async fn guest_connect_stun_inner(
    state: &AppState,
    config: GuestJoinConfig,
) -> Result<GuestStatusSnapshot, String> {
    // Ensure a prepared STUN handshake exists BEFORE stopping any active session.
    let prep = state
        .prepared_stun
        .lock()
        .take()
        .ok_or_else(|| "请先粘贴房主 RM1:H: 邀请码生成回执码".to_string())?;

    stop_active_sessions(&state).await;

    let handle = start_guest_with_prepared(prep, config, state.ui_tx.clone())
        .await
        .map_err(|e| e.to_string())?;
    let snap = handle.snapshot();
    *state.guest.lock() = Some(handle);
    Ok(snap)
}

#[tauri::command]
async fn guest_connect_stun(
    state: State<'_, AppState>,
    config: GuestJoinConfig,
) -> Result<GuestStatusSnapshot, String> {
    guest_connect_stun_inner(&state, config).await
}

#[tauri::command]
async fn guest_disconnect(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let prev = state.guest.lock().take();
    if let Some(g) = prev {
        g.disconnect().await;
    }
    let rg = state.relay_guest.lock().take();
    if let Some(rg) = rg {
        stop_relay_guard_async(rg).await;
    }
    emit_relay_status(&app, &state);
    Ok(())
}

#[tauri::command]
fn guest_set_keyboard_gamepad(
    state: State<'_, AppState>,
    enabled: bool,
    map: Option<KeyboardGamepadMap>,
) -> Result<(), String> {
    if let Some(g) = state.guest.lock().clone() {
        g.set_keyboard_gamepad(enabled, map);
    }
    Ok(())
}

#[tauri::command]
fn guest_set_xinput_index(state: State<'_, AppState>, index: Option<u32>) -> Result<(), String> {
    if let Some(g) = state.guest.lock().clone() {
        g.set_xinput_index(index);
    }
    Ok(())
}

#[tauri::command]
fn guest_set_pointer_lock(state: State<'_, AppState>, locked: bool) -> Result<(), String> {
    if let Some(g) = state.guest.lock().clone() {
        g.set_pointer_lock(locked);
    }
    Ok(())
}

#[tauri::command]
fn load_saved_keymap(app: AppHandle) -> KeyboardGamepadMap {
    if let Ok(path) = keymap_file_path(&app)
        && let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(parsed) = serde_json::from_str::<KeyboardGamepadMap>(&raw) {
                return parsed;
            }
    KeyboardGamepadMap::default()
}

#[tauri::command]
fn save_keymap(app: AppHandle, map: KeyboardGamepadMap) -> Result<(), String> {
    let path = keymap_file_path(&app)?;
    let raw = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
    std::fs::write(path, raw).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_vigem_releases() -> Result<(), String> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", "https://github.com/nefarius/ViGEmBus/releases"])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_app_version() -> String {
    current_app_version().to_string()
}

#[tauri::command]
async fn check_for_updates() -> Result<UpdateCheckResult, String> {
    tokio::task::spawn_blocking(check_for_updates_blocking)
        .await
        .map_err(|e| format!("检查更新任务异常: {e}"))?
}

#[tauri::command]
async fn download_and_install_update(
    app: AppHandle,
    state: State<'_, AppState>,
    download_url: String,
    file_name: String,
    expected_size: Option<u64>,
) -> Result<(), String> {
    let dest_dir = app
        .path()
        .app_cache_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("remoaster"))
        .join("updates");

    let app_for_progress = app.clone();
    let installer_path = tokio::task::spawn_blocking(move || {
        download_installer_blocking(
            &download_url,
            &dest_dir,
            &file_name,
            expected_size,
            |progress| {
                let _ = app_for_progress.emit("update-download-progress", &progress);
            },
        )
    })
    .await
    .map_err(|e| format!("下载更新任务异常: {e}"))??;

    // Release active streaming/network resources cleanly before launching installer.
    stop_active_sessions(&state).await;

    std::process::Command::new(&installer_path)
        .spawn()
        .map_err(|e| format!("启动安装程序失败: {e}"))?;

    let app_exit = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        app_exit.exit(0);
    });

    Ok(())
}

#[tauri::command]
fn open_release_page(url: Option<String>) -> Result<(), String> {
    let target = url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with(RELEASES_PAGE_URL))
        .unwrap_or(RELEASES_PAGE_URL);
    std::process::Command::new("cmd")
        .args(["/C", "start", "", target])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<SessionEvent>();
    let state = AppState::new(ui_tx);
    let host_exit = Arc::clone(&state.host);
    let guest_exit = Arc::clone(&state.guest);
    let relay_host_exit = Arc::clone(&state.relay_host);
    let relay_guest_exit = Arc::clone(&state.relay_guest);
    let relay_host_msg_exit = Arc::clone(&state.relay_host_message);
    let relay_config_setup = Arc::clone(&state.relay_config);
    let relay_host_events = Arc::clone(&state.relay_host);
    let relay_guest_events = Arc::clone(&state.relay_guest);
    let relay_msg_events = Arc::clone(&state.relay_host_message);
    let relay_cfg_events = Arc::clone(&state.relay_config);

    let app = tauri::Builder::default()
        .manage(state)
        .setup(move |app| {
            let loaded_relay_cfg = load_relay_config(app.handle());
            *relay_config_setup.lock() = loaded_relay_cfg;
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(ev) = ui_rx.recv().await {
                    if let SessionEvent::GuestUpdated(ref snap) = ev
                        && !snap.connected
                        && let Some(status) = cleanup_guest_relay_on_disconnect(
                            Some(&app_handle),
                            &relay_host_events,
                            &relay_guest_events,
                            &relay_msg_events,
                            &relay_cfg_events,
                        )
                        .await
                    {
                        let _ = app_handle.emit("relay-status", &status);
                    }
                    let _ = app_handle.emit("session-event", &ev);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_environment_diagnostics,
            host_start,
            host_stop,
            host_create_invite,
            host_accept_answer,
            host_set_permissions,
            host_reassign_seat,
            host_kick_guest,
            host_panic_revoke,
            host_set_p1,
            host_set_audio_muted,
            host_switch_audio,
            guest_scan_lan,
            guest_join_direct,
            guest_join_smart,
            guest_prepare_stun,
            guest_connect_stun,
            guest_disconnect,
            guest_set_keyboard_gamepad,
            guest_set_xinput_index,
            guest_set_pointer_lock,
            get_relay_status,
            save_relay_settings,
            open_easytier_repo,
            load_saved_keymap,
            save_keymap,
            open_vigem_releases,
            get_app_version,
            check_for_updates,
            download_and_install_update,
            open_release_page,
        ])
        .build(tauri::generate_context!())
        .expect("error building Remoaster Tauri application");

    app.run(move |_app_handle, event| {
        if matches!(event, RunEvent::Exit) {
            let h = host_exit.lock().take();
            let g = guest_exit.lock().take();
            if h.is_some() || g.is_some() {
                tauri::async_runtime::block_on(async move {
                    if let Some(guest) = g {
                        guest.disconnect().await;
                    }
                    if let Some(host) = h {
                        host.stop().await;
                    }
                });
            }
            stop_relay_guards(&relay_host_exit, &relay_guest_exit, &relay_host_msg_exit);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use remoaster_session::CaptureSourceConfig;

    #[tokio::test]
    async fn invalid_inputs_do_not_stop_active_host_room() {
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let state = AppState::new(ui_tx);

        let snap = host_start_inner(
            &state,
            HostConfig {
                port: Some(0),
                audio: AudioSourceConfig::Disabled,
                capture: CaptureSourceConfig::HeadlessSynthetic,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(snap.running);

        // Invalid direct address must fail BEFORE stopping the running host room
        let bad_addr = guest_join_direct_inner(
            &state,
            "not-an-ip-address".into(),
            GuestJoinConfig {
                headless: true,
                selected_xinput_index: None,
                ..Default::default()
            },
        )
        .await;
        assert!(bad_addr.is_err());
        assert!(state.host.lock().as_ref().is_some_and(|h| h.snapshot().running));

        // Missing prepared STUN join must fail BEFORE stopping the running host room
        let missing_prep = guest_connect_stun_inner(
            &state,
            GuestJoinConfig {
                headless: true,
                selected_xinput_index: None,
                ..Default::default()
            },
        )
        .await;
        assert!(missing_prep.is_err());
        assert!(state.host.lock().as_ref().is_some_and(|h| h.snapshot().running));

        // Invalid window host config must fail BEFORE stopping the running host room
        let bad_host = host_start_inner(
            &state,
            HostConfig {
                port: Some(0),
                audio: AudioSourceConfig::Disabled,
                capture: CaptureSourceConfig::Window { hwnd: 0, pid: 0 },
                ..Default::default()
            },
        )
        .await;
        assert!(bad_host.is_err());
        assert!(state.host.lock().as_ref().is_some_and(|h| h.snapshot().running));

        stop_active_sessions(&state).await;
        assert!(state.host.lock().is_none());
    }

    #[tokio::test]
    async fn guest_relay_disconnect_cleanup_does_not_reentrant_deadlock() {
        let Some(exe) = resolve_easytier_exe(None) else {
            panic!("bundled easytier-core.exe missing from resources/easytier/");
        };
        let (ui_tx, _ui_rx) = mpsc::unbounded_channel();
        let state = AppState::new(ui_tx);
        let fwd_port = relay::allocate_local_udp_port().unwrap();
        let args = relay::build_guest_relay_args(
            &[0x11; 16],
            &[0x22; 32],
            &[0x33; 32],
            fwd_port,
            47891,
            &["tcp://127.0.0.1:9".to_string()],
        );
        let guard = relay::RelayProcessGuard::spawn_for_test(&exe, &args).unwrap();
        *state.relay_guest.lock() = Some(guard);

        let snap = tokio::time::timeout(
            Duration::from_secs(3),
            cleanup_guest_relay_on_disconnect(
                None,
                &state.relay_host,
                &state.relay_guest,
                &state.relay_host_message,
                &state.relay_config,
            ),
        )
        .await
        .expect("cleanup_guest_relay_on_disconnect must not deadlock on relay_guest mutex")
        .expect("expected relay status snapshot after stopping active guest relay");

        assert!(!snap.guest_active);
        assert!(state.relay_guest.lock().is_none());
    }
}
