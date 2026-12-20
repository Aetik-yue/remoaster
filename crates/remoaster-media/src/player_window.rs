use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::Mutex;
use remoaster_proto::{KeyEvent, MouseButton, MouseEventKind};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, HBRUSH, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_F11, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_O,
    VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RegisterRawInputDevices, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, ClipCursor, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE, GWLP_USERDATA, GetClientRect,
    GetMessageW, GetWindowLongPtrW, GetWindowLongW, GetWindowPlacement, HMENU, IDC_ARROW,
    IsWindow, LoadCursorW, MSG, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOOWNERZORDER, SWP_NOZORDER, SetCursorPos, SetWindowLongPtrW,
    SetWindowLongW, SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowCursor, ShowWindow,
    TranslateMessage, WINDOWPLACEMENT, WM_APP, WM_CLOSE, WM_DESTROY, WM_INPUT, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    WS_POPUP, WS_VISIBLE,
};
use windows::core::{HSTRING, Interface, w};

use crate::d3d::{
    GpuVideoProcessor, compute_letterbox_rects, create_d3d11_device_for_adapter, create_nv12_staging,
    create_texture2d, write_nv12_staging,
};
use crate::error::MediaError;
use crate::mf_codec::DecodedVideoFrame;

const WM_USER_NEW_FRAME: u32 = WM_APP + 1;
const WM_USER_SHUTDOWN: u32 = WM_APP + 2;

#[derive(Debug, Clone)]
pub enum PlayerWindowEvent {
    Key(KeyEvent),
    Mouse(MouseEventKind),
    FocusChanged(bool),
    PointerLockChanged(bool),
    Closed,
}

#[derive(Debug, Clone, Default)]
pub struct HudStats {
    pub seat_label: String,
    pub rtt_ms: f32,
    pub jitter_ms: f32,
    pub loss_pct: f32,
    pub path_label: String,
    pub decode_ms: f32,
    pub fps: f32,
    pub pointer_locked: bool,
}

struct SharedPlayerState {
    latest_frame: Option<DecodedVideoFrame>,
    hud_stats: HudStats,
    hud_visible: bool,
    pointer_lock_requested: bool,
    hwnd_raw: isize,
}

pub struct MediaGuestPlayer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shared: Arc<Mutex<SharedPlayerState>>,
    frame_pending: Arc<AtomicBool>,
    event_rx: Receiver<PlayerWindowEvent>,
    stop: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    exited: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

// SAFETY: Underlying ID3D11Device has ID3D11Multithread::SetMultithreadProtected(true)
// enabled, and all shared window state mutations are synchronized via Mutex + PostMessageW.
unsafe impl Send for MediaGuestPlayer {}
unsafe impl Sync for MediaGuestPlayer {}

impl MediaGuestPlayer {
    pub fn launch(title: String, init_width: u32, init_height: u32) -> Result<Self, MediaError> {
        let (device, context, _) = create_d3d11_device_for_adapter(None)?;
        let shared = Arc::new(Mutex::new(SharedPlayerState {
            latest_frame: None,
            hud_stats: HudStats {
                seat_label: "P?".into(),
                path_label: "直连".into(),
                ..Default::default()
            },
            hud_visible: true,
            pointer_lock_requested: false,
            hwnd_raw: 0,
        }));
        let frame_pending = Arc::new(AtomicBool::new(false));
        let (event_tx, event_rx) = unbounded();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(), String>>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_id = Arc::new(AtomicU32::new(0));
        let exited = Arc::new(AtomicBool::new(false));

        let dev_bg = device.clone();
        let ctx_bg = context.clone();
        let shared_bg = Arc::clone(&shared);
        let pending_bg = Arc::clone(&frame_pending);
        let stop_bg = Arc::clone(&stop);
        let tid_bg = Arc::clone(&thread_id);
        let exited_bg = Arc::clone(&exited);

        let thread = std::thread::spawn(move || {
            run_player_window_thread(
                title,
                init_width.max(640),
                init_height.max(360),
                dev_bg,
                ctx_bg,
                shared_bg,
                pending_bg,
                event_tx,
                ready_tx,
                stop_bg,
                tid_bg,
                exited_bg,
            );
        });

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                device,
                context,
                shared,
                frame_pending,
                event_rx,
                stop,
                thread_id,
                exited,
                thread: Some(thread),
            }),
            Ok(Err(msg)) => Err(MediaError::CaptureNotFound(msg)),
            Err(_) => Err(MediaError::WindowClosed),
        }
    }

    pub fn d3d11_device(&self) -> ID3D11Device {
        self.device.clone()
    }

    pub fn d3d11_context(&self) -> ID3D11DeviceContext {
        self.context.clone()
    }

    pub fn event_receiver(&self) -> &Receiver<PlayerWindowEvent> {
        &self.event_rx
    }

    pub fn present_frame(&self, frame: DecodedVideoFrame) {
        let hwnd_raw = {
            let mut st = self.shared.lock();
            st.latest_frame = Some(frame);
            st.hwnd_raw
        };
        if hwnd_raw != 0 && !self.frame_pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(HWND(hwnd_raw as _)),
                    WM_USER_NEW_FRAME,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    pub fn update_hud(&self, stats: HudStats) {
        let mut st = self.shared.lock();
        st.hud_stats = stats;
    }

    pub fn set_pointer_lock(&self, locked: bool) {
        let hwnd_raw = {
            let mut st = self.shared.lock();
            st.pointer_lock_requested = locked;
            st.hud_stats.pointer_locked = locked;
            st.hwnd_raw
        };
        if hwnd_raw != 0 {
            unsafe {
                let _ = InvalidateRect(Some(HWND(hwnd_raw as _)), None, false);
            }
        }
    }

    /// Signals the player window message loop to exit without blocking the caller.
    pub fn request_close(&self) {
        self.stop.store(true, Ordering::Release);
        let hwnd_raw = self.shared.lock().hwnd_raw;
        let mut posted = false;
        if hwnd_raw != 0 {
            unsafe {
                posted = PostMessageW(
                    Some(HWND(hwnd_raw as _)),
                    WM_USER_SHUTDOWN,
                    WPARAM(0),
                    LPARAM(0),
                )
                .is_ok();
            }
        }
        if !posted {
            let tid = self.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    pub fn close(&mut self) {
        self.request_close();
        if let Some(h) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(1500);
            let mut next_nudge = Instant::now() + Duration::from_millis(60);
            while !self.exited.load(Ordering::Acquire) && Instant::now() < deadline {
                if Instant::now() >= next_nudge {
                    self.request_close();
                    let tid = self.thread_id.load(Ordering::Acquire);
                    if tid != 0 {
                        unsafe {
                            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
                        }
                    }
                    next_nudge = Instant::now() + Duration::from_millis(120);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.exited.load(Ordering::Acquire) {
                let _ = h.join();
            }
            // If a display driver hung indefinitely inside Present/DXGI, detach instead of freezing the UI.
        }
    }
}

impl Drop for MediaGuestPlayer {
    fn drop(&mut self) {
        self.close();
    }
}

struct CachedHudTarget {
    surface_ptr: usize,
    rt: ID2D1RenderTarget,
    bg_brush: ID2D1SolidColorBrush,
    text_brush: ID2D1SolidColorBrush,
}

struct WindowCtx {
    hwnd: HWND,
    // Drop dependent D2D / video processor / staging resources BEFORE swapchain & D3D11 device.
    hud_targets: Vec<CachedHudTarget>,
    processor: Option<GpuVideoProcessor>,
    staging_upload: Option<(ID3D11Texture2D, ID3D11Texture2D, u32, u32)>,
    dwrite_format: Option<IDWriteTextFormat>,
    d2d_factory: Option<ID2D1Factory>,
    swapchain: IDXGISwapChain1,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    last_title_update: Instant,
    shared: Arc<Mutex<SharedPlayerState>>,
    frame_pending: Arc<AtomicBool>,
    event_tx: Sender<PlayerWindowEvent>,
    client_w: u32,
    client_h: u32,
    fullscreen: bool,
    saved_placement: WINDOWPLACEMENT,
    pointer_locked: bool,
    cursor_hidden: bool,
    base_title: String,
}

impl WindowCtx {
    fn set_pointer_lock(&mut self, lock: bool) {
        unsafe {
            if lock == self.pointer_locked {
                return;
            }
            self.pointer_locked = lock;
            if lock {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                let mut tl = POINT {
                    x: rc.left,
                    y: rc.top,
                };
                let mut br = POINT {
                    x: rc.right,
                    y: rc.bottom,
                };
                let _ = ClientToScreen(self.hwnd, &mut tl);
                let _ = ClientToScreen(self.hwnd, &mut br);
                let clip = RECT {
                    left: tl.x,
                    top: tl.y,
                    right: br.x,
                    bottom: br.y,
                };
                let _ = ClipCursor(Some(&clip));
                let cx = (tl.x + br.x) / 2;
                let cy = (tl.y + br.y) / 2;
                let _ = SetCursorPos(cx, cy);
                if !self.cursor_hidden {
                    ShowCursor(false);
                    self.cursor_hidden = true;
                }
            } else {
                let _ = ClipCursor(None);
                if self.cursor_hidden {
                    ShowCursor(true);
                    self.cursor_hidden = false;
                }
            }
            self.shared.lock().hud_stats.pointer_locked = lock;
            let _ = self.event_tx.send(PlayerWindowEvent::PointerLockChanged(lock));
        }
    }

    fn toggle_fullscreen(&mut self) {
        unsafe {
            let style = GetWindowLongW(self.hwnd, GWL_STYLE) as u32;
            if !self.fullscreen {
                self.saved_placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(self.hwnd, &mut self.saved_placement);
                let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let _ = SetWindowLongW(
                        self.hwnd,
                        GWL_STYLE,
                        (style & !(WS_OVERLAPPEDWINDOW.0)) as i32 | (WS_POPUP.0 as i32),
                    );
                    let r = mi.rcMonitor;
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    );
                    self.fullscreen = true;
                }
            } else {
                let _ = SetWindowLongW(
                    self.hwnd,
                    GWL_STYLE,
                    (style & !(WS_POPUP.0)) as i32 | (WS_OVERLAPPEDWINDOW.0 as i32),
                );
                let _ = SetWindowPlacement(self.hwnd, &self.saved_placement);
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                );
                self.fullscreen = false;
            }
        }
    }

    fn resize_swapchain(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.client_w = w;
        self.client_h = h;
        self.processor = None;
        // Release all cached D2D render targets holding references to swapchain backbuffers
        self.hud_targets.clear();
        unsafe {
            let _ = self.swapchain.ResizeBuffers(
                3,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            );
        }
    }

    fn render_latest(&mut self) {
        self.frame_pending.store(false, Ordering::Release);
        let (frame_opt, hud_visible, stats, req_lock) = {
            let mut st = self.shared.lock();
            (
                st.latest_frame.take(),
                st.hud_visible,
                st.hud_stats.clone(),
                st.pointer_lock_requested,
            )
        };
        if req_lock != self.pointer_locked {
            self.set_pointer_lock(req_lock);
        }

        let Some(frame) = frame_opt else {
            return;
        };

        let (src_tex, src_w, src_h) = match frame {
            DecodedVideoFrame::D3D11Texture {
                texture,
                width,
                height,
            } => (texture, width, height),
            DecodedVideoFrame::CpuNv12 {
                data,
                stride,
                width,
                height,
            } => {
                if self
                    .staging_upload
                    .as_ref()
                    .is_none_or(|(_, _, w, h)| *w != width || *h != height)
                {
                    let Ok(st) = create_nv12_staging(&self.device, width, height, true) else {
                        return;
                    };
                    let Ok(gpu) = create_texture2d(
                        &self.device,
                        width,
                        height,
                        DXGI_FORMAT_NV12,
                        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                        D3D11_USAGE_DEFAULT,
                        D3D11_CPU_ACCESS_FLAG(0),
                    ) else {
                        return;
                    };
                    self.staging_upload = Some((st, gpu, width, height));
                }
                let (staging, gpu, _, _) = self.staging_upload.as_ref().unwrap();
                if write_nv12_staging(&self.context, staging, width, height, stride, &data).is_err()
                {
                    return;
                }
                unsafe {
                    self.context.CopyResource(gpu, staging);
                }
                (gpu.clone(), width, height)
            }
        };

        unsafe {
            let Ok(backbuffer) = self.swapchain.GetBuffer::<ID3D11Texture2D>(0) else {
                return;
            };
            let mut bb_desc = D3D11_TEXTURE2D_DESC::default();
            backbuffer.GetDesc(&mut bb_desc);
            let dst_w = bb_desc.Width.max(2);
            let dst_h = bb_desc.Height.max(2);

            let need_new_proc = self
                .processor
                .as_ref()
                .is_none_or(|p| p.dims() != (src_w, src_h, dst_w, dst_h));
            if need_new_proc {
                self.processor =
                    GpuVideoProcessor::new(&self.device, &self.context, src_w, src_h, dst_w, dst_h)
                        .ok();
            }

            if let Some(ref proc) = self.processor {
                let (dst_rect, _) = compute_letterbox_rects(src_w, src_h, dst_w, dst_h);
                let _ = proc.convert(&src_tex, &backbuffer, dst_rect);
            }

            if hud_visible {
                self.draw_hud(&backbuffer, &stats);
            } else if self.last_title_update.elapsed() >= Duration::from_millis(500) {
                self.last_title_update = Instant::now();
                let title = HSTRING::from(format!(
                    "{} — {} | {:.1}ms | {:.1}%丢包",
                    self.base_title, stats.seat_label, stats.rtt_ms, stats.loss_pct
                ));
                let _ = SetWindowTextW(self.hwnd, &title);
            }

            // FLIP_DISCARD with Flags=0 and SyncInterval=0 presents tear-free (mailbox/discard
            // synchronized to VBlank by DWM/DXGI) without blocking input processing on VSync.
            let _ = self.swapchain.Present(0, DXGI_PRESENT(0));
        }
    }

    fn draw_hud(&mut self, backbuffer: &ID3D11Texture2D, stats: &HudStats) {
        let (Some(d2d), Some(fmt)) = (&self.d2d_factory, &self.dwrite_format) else {
            return;
        };
        unsafe {
            let Ok(dxgi_surf) = backbuffer.cast::<IDXGISurface>() else {
                return;
            };
            let surface_ptr = dxgi_surf.as_raw() as usize;
            let idx = if let Some(pos) = self
                .hud_targets
                .iter()
                .position(|t| t.surface_ptr == surface_ptr)
            {
                pos
            } else {
                if self.hud_targets.len() >= 4 {
                    self.hud_targets.clear();
                }
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let Ok(rt): Result<ID2D1RenderTarget, _> =
                    d2d.CreateDxgiSurfaceRenderTarget(&dxgi_surf, &props)
                else {
                    return;
                };
                let bg_color = D2D1_COLOR_F {
                    r: 0.05,
                    g: 0.07,
                    b: 0.11,
                    a: 0.76,
                };
                let text_color = D2D1_COLOR_F {
                    r: 0.90,
                    g: 0.95,
                    b: 1.0,
                    a: 0.96,
                };
                let (Ok(bg_brush), Ok(text_brush)) = (
                    rt.CreateSolidColorBrush(&bg_color, None),
                    rt.CreateSolidColorBrush(&text_color, None),
                ) else {
                    return;
                };
                self.hud_targets.push(CachedHudTarget {
                    surface_ptr,
                    rt,
                    bg_brush,
                    text_brush,
                });
                self.hud_targets.len() - 1
            };

            let target = &self.hud_targets[idx];
            let lock_hint = if stats.pointer_locked {
                "鼠标锁定中(Ctrl+Alt释放)"
            } else {
                "Ctrl+Shift+O 隐藏HUD | F11 全屏"
            };
            let text = format!(
                "{} | {} | RTT {:.1}ms | 抖动 {:.1}ms | 丢包 {:.1}% | 解码 {:.1}ms | {:.0}fps | {}",
                stats.seat_label,
                stats.path_label,
                stats.rtt_ms,
                stats.jitter_ms,
                stats.loss_pct,
                stats.decode_ms,
                stats.fps,
                lock_hint
            );
            let wide: Vec<u16> = text.encode_utf16().collect();

            target.rt.BeginDraw();
            let rect = D2D_RECT_F {
                left: 12.0,
                top: 12.0,
                right: 680.0,
                bottom: 40.0,
            };
            target.rt.FillRectangle(&rect, &target.bg_brush);
            let text_rect = D2D_RECT_F {
                left: 20.0,
                top: 15.0,
                right: 672.0,
                bottom: 38.0,
            };
            target.rt.DrawText(
                &wide,
                fmt,
                &text_rect,
                &target.text_brush,
                Default::default(),
                Default::default(),
            );
            if target.rt.EndDraw(None, None).is_err() {
                self.hud_targets.clear();
            }
        }
    }
}

struct ExitFlagGuard(Arc<AtomicBool>);

impl Drop for ExitFlagGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_player_window_thread(
    title: String,
    width: u32,
    height: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    shared: Arc<Mutex<SharedPlayerState>>,
    frame_pending: Arc<AtomicBool>,
    event_tx: Sender<PlayerWindowEvent>,
    ready_tx: crossbeam_channel::Sender<Result<(), String>>,
    stop: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    exited: Arc<AtomicBool>,
) {
    let _exit_guard = ExitFlagGuard(exited);
    unsafe {
        thread_id.store(GetCurrentThreadId(), Ordering::Release);
        let com_inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        struct ComUninitGuard(bool);
        impl Drop for ComUninitGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }
        let _com_guard = ComUninitGuard(com_inited);

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("RemoasterPlayerWindowClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH::default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let _ = AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false);
        let win_w = rect.right - rect.left;
        let win_h = rect.bottom - rect.top;

        let title_h = HSTRING::from(title.clone());
        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            class_name,
            &title_h,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            win_w,
            win_h,
            None,
            None::<HMENU>,
            Some(hinstance.into()),
            None,
        ) else {
            let _ = ready_tx.send(Err("CreateWindowExW failed".into()));
            return;
        };

        let dxgi_dev: IDXGIDevice = match device.cast() {
            Ok(d) => d,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                let _ = ready_tx.send(Err(e.to_string()));
                return;
            }
        };
        let Ok(adapter) = dxgi_dev.GetAdapter() else {
            let _ = DestroyWindow(hwnd);
            let _ = ready_tx.send(Err("GetAdapter failed".into()));
            return;
        };
        let Ok(factory) = adapter.GetParent::<IDXGIFactory2>() else {
            let _ = DestroyWindow(hwnd);
            let _ = ready_tx.send(Err("GetParent IDXGIFactory2 failed".into()));
            return;
        };
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: 0,
        };

        let swapchain = match factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None) {
            Ok(sc) => sc,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                let _ = ready_tx.send(Err(format!("CreateSwapChainForHwnd failed: {e}")));
                return;
            }
        };

        // Register raw mouse input for relative camera games
        let rid = [RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        }];
        let _ = RegisterRawInputDevices(&rid, std::mem::size_of::<RAWINPUTDEVICE>() as u32);

        let d2d_factory: Option<ID2D1Factory> =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok();
        let dwrite_format: Option<IDWriteTextFormat> =
            DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                .ok()
                .and_then(|dw| {
                    dw.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        13.0,
                        w!("zh-CN"),
                    )
                    .ok()
                });

        let ctx_box = Box::new(WindowCtx {
            hwnd,
            device,
            context,
            swapchain,
            processor: None,
            staging_upload: None,
            d2d_factory,
            dwrite_format,
            hud_targets: Vec::new(),
            last_title_update: Instant::now() - Duration::from_secs(1),
            shared: Arc::clone(&shared),
            frame_pending,
            event_tx: event_tx.clone(),
            client_w: width,
            client_h: height,
            fullscreen: false,
            saved_placement: WINDOWPLACEMENT::default(),
            pointer_locked: false,
            cursor_hidden: false,
            base_title: title,
        });
        let ctx_ptr = Box::into_raw(ctx_box);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);
        shared.lock().hwnd_raw = hwnd.0 as isize;
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = ready_tx.send(Ok(()));

        // Event-driven GetMessageW loop: wakes in microseconds on WM_USER_NEW_FRAME / input
        // without polling sleeps (which quantize to 15.6 ms on default Windows timer resolution).
        let mut msg = MSG::default();
        while !stop.load(Ordering::Acquire) {
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                stop.store(true, Ordering::Release);
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Cleanup in deterministic order:
        // 1. Stop other threads from posting to hwnd and drop any pending frame texture.
        {
            let mut st = shared.lock();
            st.hwnd_raw = 0;
            st.latest_frame = None;
        }
        // 2. Unregister raw mouse sink so it never lingers on a dead HWND.
        let remove_rid = [RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        }];
        let _ = RegisterRawInputDevices(&remove_rid, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        // 3. Detach WindowCtx from HWND before DestroyWindow so wnd_proc never aliases ctx.
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        // 4. Reclaim & drop WindowCtx (releasing D2D targets, VideoProcessor, SwapChain while HWND is valid).
        {
            let mut boxed = Box::from_raw(ctx_ptr);
            boxed.set_pointer_lock(false);
            boxed.hud_targets.clear();
            boxed.processor = None;
            boxed.staging_upload = None;
        }
        // 5. Destroy the native window explicitly on every exit path.
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
        let _ = event_tx.send(PlayerWindowEvent::Closed);
    }
}

fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowCtx;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ctx = &mut *ptr;

        match msg {
            WM_USER_NEW_FRAME => {
                ctx.render_latest();
                LRESULT(0)
            }
            WM_USER_SHUTDOWN => {
                ctx.set_pointer_lock(false);
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_CLOSE => {
                ctx.set_pointer_lock(false);
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_SIZE => {
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                ctx.resize_swapchain(w, h);
                LRESULT(0)
            }
            WM_SETFOCUS => {
                let _ = ctx.event_tx.send(PlayerWindowEvent::FocusChanged(true));
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                ctx.set_pointer_lock(false);
                ctx.shared.lock().pointer_lock_requested = false;
                let _ = ctx.event_tx.send(PlayerWindowEvent::FocusChanged(false));
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let pressed = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let vk = wparam.0 as u16;
                let flags = lparam.0 as u32;
                let scan_code = ((flags >> 16) & 0xFF) as u16;
                let extended = (flags & (1 << 24)) != 0;

                let ctrl = is_key_down(VK_CONTROL.0 as i32)
                    || is_key_down(VK_LCONTROL.0 as i32)
                    || is_key_down(VK_RCONTROL.0 as i32)
                    || vk == VK_CONTROL.0
                    || vk == VK_LCONTROL.0
                    || vk == VK_RCONTROL.0;
                let shift = is_key_down(VK_SHIFT.0 as i32)
                    || is_key_down(VK_LSHIFT.0 as i32)
                    || is_key_down(VK_RSHIFT.0 as i32);
                let alt = is_key_down(VK_MENU.0 as i32)
                    || is_key_down(VK_LMENU.0 as i32)
                    || is_key_down(VK_RMENU.0 as i32)
                    || (flags & (1 << 29)) != 0
                    || vk == VK_MENU.0
                    || vk == VK_LMENU.0
                    || vk == VK_RMENU.0;

                if pressed && (vk == VK_F11.0 || (alt && vk == VK_RETURN.0)) {
                    ctx.toggle_fullscreen();
                    return LRESULT(0);
                }
                if pressed && ctrl && shift && vk == VK_O.0 {
                    let mut st = ctx.shared.lock();
                    st.hud_visible = !st.hud_visible;
                    return LRESULT(0);
                }
                if pressed && ctrl && alt && ctx.pointer_locked {
                    ctx.shared.lock().pointer_lock_requested = false;
                    ctx.set_pointer_lock(false);
                    return LRESULT(0);
                }

                let _ = ctx.event_tx.send(PlayerWindowEvent::Key(KeyEvent {
                    vk,
                    scan_code,
                    pressed,
                    extended,
                }));
                LRESULT(0)
            }
            WM_INPUT => {
                if ctx.pointer_locked {
                    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
                    let mut raw = RAWINPUT::default();
                    let copied = GetRawInputData(
                        HRAWINPUT(lparam.0 as _),
                        RID_INPUT,
                        Some(&mut raw as *mut RAWINPUT as _),
                        &mut size,
                        std::mem::size_of::<RAWINPUTHEADER>() as u32,
                    );
                    if copied != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
                        let dx = raw.data.mouse.lLastX;
                        let dy = raw.data.mouse.lLastY;
                        if dx != 0 || dy != 0 {
                            let _ = ctx.event_tx.send(PlayerWindowEvent::Mouse(
                                MouseEventKind::MoveRelative { dx, dy },
                            ));
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                if !ctx.pointer_locked && ctx.client_w > 0 && ctx.client_h > 0 {
                    let x = (lparam.0 as i16) as f32 / ctx.client_w as f32;
                    let y = ((lparam.0 >> 16) as i16) as f32 / ctx.client_h as f32;
                    let _ = ctx.event_tx.send(PlayerWindowEvent::Mouse(
                        MouseEventKind::MoveAbsolute {
                            x: x.clamp(0.0, 1.0),
                            y: y.clamp(0.0, 1.0),
                        },
                    ));
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
            | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
                let (button, pressed) = match msg {
                    WM_LBUTTONDOWN => (MouseButton::Left, true),
                    WM_LBUTTONUP => (MouseButton::Left, false),
                    WM_RBUTTONDOWN => (MouseButton::Right, true),
                    WM_RBUTTONUP => (MouseButton::Right, false),
                    WM_MBUTTONDOWN => (MouseButton::Middle, true),
                    WM_MBUTTONUP => (MouseButton::Middle, false),
                    WM_XBUTTONDOWN => {
                        let xb = ((wparam.0 >> 16) & 0xFFFF) as u16;
                        (if xb == 1 { MouseButton::X1 } else { MouseButton::X2 }, true)
                    }
                    _ => {
                        let xb = ((wparam.0 >> 16) & 0xFFFF) as u16;
                        (if xb == 1 { MouseButton::X1 } else { MouseButton::X2 }, false)
                    }
                };
                let _ = ctx.event_tx.send(PlayerWindowEvent::Mouse(
                    MouseEventKind::Button { button, pressed },
                ));
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) / 120;
                let _ = ctx.event_tx.send(PlayerWindowEvent::Mouse(
                    MouseEventKind::Wheel {
                        delta_x: 0,
                        delta_y: delta * 120,
                    },
                ));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
