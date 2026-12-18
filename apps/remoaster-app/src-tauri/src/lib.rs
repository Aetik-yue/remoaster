mod updater;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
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
use remoaster_net::{DEFAULT_STUN_SERVERS, PeerKeypair, PreparedStunJoin};
use remoaster_proto::SeatId;
use remoaster_session::{
    AudioSourceConfig, GuestJoinConfig, GuestSessionHandle, GuestStatusSnapshot, HostConfig,
    HostSessionHandle, HostStatusSnapshot, LanRoomInfo, SessionEvent, StunJoinPrepResult,
    discover_lan_rooms, prepare_guest_stun_join_with_keypair, start_guest_direct_with_keypair,
    start_guest_with_prepared, start_host_session, validate_host_config,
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
            prepared_stun: Arc::new(Mutex::new(None)),
            cached_encoder: Arc::new(Mutex::new(None)),
            guest_keypair,
            ui_tx,
        }
    }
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

async fn stop_active_sessions(
    host_slot: &Arc<Mutex<Option<HostSessionHandle>>>,
    guest_slot: &Arc<Mutex<Option<GuestSessionHandle>>>,
) {
    let prev_host = host_slot.lock().take();
    if let Some(h) = prev_host {
        h.stop().await;
    }
    let prev_guest = guest_slot.lock().take();
    if let Some(g) = prev_guest {
        g.disconnect().await;
    }
}

async fn host_start_inner(
    state: &AppState,
    config: HostConfig,
) -> Result<HostStatusSnapshot, String> {
    validate_host_config(&config).map_err(|e| e.to_string())?;
    stop_active_sessions(&state.host, &state.guest).await;

    let handle = start_host_session(config, state.ui_tx.clone()).map_err(|e| e.to_string())?;
    let snap = handle.snapshot();
    *state.host.lock() = Some(handle);
    Ok(snap)
}

#[tauri::command]
async fn host_start(
    state: State<'_, AppState>,
    config: HostConfig,
) -> Result<HostStatusSnapshot, String> {
    host_start_inner(&state, config).await
}

#[tauri::command]
async fn host_stop(state: State<'_, AppState>) -> Result<(), String> {
    let prev = state.host.lock().take();
    if let Some(h) = prev {
        h.stop().await;
    }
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
    stop_active_sessions(&state.host, &state.guest).await;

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

    stop_active_sessions(&state.host, &state.guest).await;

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
async fn guest_disconnect(state: State<'_, AppState>) -> Result<(), String> {
    let prev = state.guest.lock().take();
    if let Some(g) = prev {
        g.disconnect().await;
    }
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
    stop_active_sessions(&state.host, &state.guest).await;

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

    let app = tauri::Builder::default()
        .manage(state)
        .setup(move |app| {
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(ev) = ui_rx.recv().await {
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
            guest_prepare_stun,
            guest_connect_stun,
            guest_disconnect,
            guest_set_keyboard_gamepad,
            guest_set_xinput_index,
            guest_set_pointer_lock,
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

        stop_active_sessions(&state.host, &state.guest).await;
        assert!(state.host.lock().is_none());
    }
}
