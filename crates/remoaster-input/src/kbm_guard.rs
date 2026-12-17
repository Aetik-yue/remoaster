use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use remoaster_proto::{KeyEvent, MouseButton, MouseEventKind, NormalizedRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY,
    VK_BACK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MSG, PM_REMOVE, PeekMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_HOTKEY,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Pure function mapping Guest normalized [0..1] window coords through Host `ContentViewport`
/// (stripping letterbox bars) into Windows `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` [0..65535].
pub fn map_normalized_to_virtual_desktop(
    norm_x: f32,
    norm_y: f32,
    content_rect: NormalizedRect,
    capture_bounds: CaptureBounds,
    virtual_screen: CaptureBounds,
) -> (i32, i32) {
    let rel_x = if content_rect.width > 0.001 {
        ((norm_x - content_rect.x) / content_rect.width).clamp(0.0, 1.0)
    } else {
        norm_x.clamp(0.0, 1.0)
    };
    let rel_y = if content_rect.height > 0.001 {
        ((norm_y - content_rect.y) / content_rect.height).clamp(0.0, 1.0)
    } else {
        norm_y.clamp(0.0, 1.0)
    };

    let px_x = capture_bounds.left as f32 + rel_x * capture_bounds.width.max(1) as f32;
    let px_y = capture_bounds.top as f32 + rel_y * capture_bounds.height.max(1) as f32;

    let vx = ((px_x - virtual_screen.left as f32) / virtual_screen.width.max(1) as f32)
        .clamp(0.0, 1.0);
    let vy = ((px_y - virtual_screen.top as f32) / virtual_screen.height.max(1) as f32)
        .clamp(0.0, 1.0);

    (
        (vx * 65535.0).round() as i32,
        (vy * 65535.0).round() as i32,
    )
}

pub fn current_virtual_desktop_bounds() -> CaptureBounds {
    unsafe {
        CaptureBounds {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

pub fn is_dangerous_shortcut(vk: u16, held_vks: &HashSet<(u16, bool)>) -> bool {
    // Block Windows keys completely
    if vk == 0x5B || vk == 0x5C {
        return true;
    }

    let is_down = |codes: &[u16]| {
        held_vks
            .iter()
            .any(|(held_vk, _)| codes.contains(held_vk))
    };

    let alt = is_down(&[0x12, 0xA4, 0xA5]);
    let ctrl = is_down(&[0x11, 0xA2, 0xA3]);
    let shift = is_down(&[0x10, 0xA0, 0xA1]);

    // Alt+F4 or Alt+Tab
    if alt && (vk == 0x73 || vk == 0x09) {
        return true;
    }
    // Ctrl+Shift+Esc (Task Manager)
    if ctrl && shift && vk == 0x1B {
        return true;
    }
    // Ctrl+Alt+Del
    if ctrl && alt && vk == 0x2E {
        return true;
    }

    false
}

pub trait KbmBackend: Send {
    fn send_key(&mut self, vk: u16, scan_code: u16, pressed: bool, extended: bool);
    fn send_mouse_abs(&mut self, abs_x: i32, abs_y: i32);
    fn send_mouse_rel(&mut self, dx: i32, dy: i32);
    fn send_mouse_button(&mut self, button: MouseButton, pressed: bool);
    fn send_mouse_wheel(&mut self, delta_y: i16);
}

#[derive(Default)]
pub struct Win32SendInputBackend;

impl KbmBackend for Win32SendInputBackend {
    fn send_key(&mut self, vk: u16, scan_code: u16, pressed: bool, extended: bool) {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if !pressed {
            flags |= KEYEVENTF_KEYUP;
        }
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if scan_code != 0 {
            flags |= KEYEVENTF_SCANCODE;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan_code,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_mouse_abs(&mut self, abs_x: i32, abs_y: i32) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: abs_x,
                    dy: abs_y,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_mouse_rel(&mut self, dx: i32, dy: i32) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_mouse_button(&mut self, button: MouseButton, pressed: bool) {
        let (flags, mouse_data): (MOUSE_EVENT_FLAGS, u32) = match (button, pressed) {
            (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
            (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (MouseButton::X1, true) => (MOUSEEVENTF_XDOWN, 1),
            (MouseButton::X1, false) => (MOUSEEVENTF_XUP, 1),
            (MouseButton::X2, true) => (MOUSEEVENTF_XDOWN, 2),
            (MouseButton::X2, false) => (MOUSEEVENTF_XUP, 2),
        };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_mouse_wheel(&mut self, delta_y: i16) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta_y as i32 as u32,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }
}

/// Host-side keyboard & mouse injector enforcing dangerous-hotkey filtering and Zero-Out Invariant.
pub struct HostKbmInjector<B: KbmBackend = Win32SendInputBackend> {
    backend: B,
    held_keys: HashMap<u32, HashSet<(u16, bool)>>,
    held_scans: HashMap<(u32, u16, bool), u16>,
    held_buttons: HashMap<u32, HashSet<MouseButton>>,
}

impl HostKbmInjector<Win32SendInputBackend> {
    pub fn new() -> Self {
        Self::with_backend(Win32SendInputBackend)
    }
}

impl Default for HostKbmInjector<Win32SendInputBackend> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: KbmBackend> HostKbmInjector<B> {
    pub fn with_backend(backend: B) -> Self {
        Self {
            backend,
            held_keys: HashMap::new(),
            held_scans: HashMap::new(),
            held_buttons: HashMap::new(),
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn inject_keyboard(&mut self, session_id: u32, allow_keyboard: bool, events: &[KeyEvent]) {
        if !allow_keyboard {
            return;
        }
        let held = self.held_keys.entry(session_id).or_default();
        for ev in events {
            if ev.pressed {
                if is_dangerous_shortcut(ev.vk, held) {
                    continue;
                }
                held.insert((ev.vk, ev.extended));
                self.held_scans
                    .insert((session_id, ev.vk, ev.extended), ev.scan_code);
                self.backend.send_key(ev.vk, ev.scan_code, true, ev.extended);
            } else {
                held.remove(&(ev.vk, ev.extended));
                self.held_scans.remove(&(session_id, ev.vk, ev.extended));
                self.backend.send_key(ev.vk, ev.scan_code, false, ev.extended);
            }
        }
    }

    pub fn inject_mouse(
        &mut self,
        session_id: u32,
        allow_mouse: bool,
        kind: MouseEventKind,
        content_rect: NormalizedRect,
        capture_bounds: CaptureBounds,
        virtual_desktop: CaptureBounds,
    ) {
        if !allow_mouse {
            return;
        }
        match kind {
            MouseEventKind::MoveAbsolute { x, y } => {
                let (ax, ay) = map_normalized_to_virtual_desktop(
                    x,
                    y,
                    content_rect,
                    capture_bounds,
                    virtual_desktop,
                );
                self.backend.send_mouse_abs(ax, ay);
            }
            MouseEventKind::MoveRelative { dx, dy } => {
                self.backend.send_mouse_rel(dx, dy);
            }
            MouseEventKind::Button { button, pressed } => {
                let btns = self.held_buttons.entry(session_id).or_default();
                if pressed {
                    btns.insert(button);
                } else {
                    btns.remove(&button);
                }
                self.backend.send_mouse_button(button, pressed);
            }
            MouseEventKind::Wheel { delta_y, .. } => {
                self.backend.send_mouse_wheel(delta_y);
            }
        }
    }

    /// Zero-Out Invariant: releases every keyboard key and mouse button still held by `session_id`.
    pub fn zero_session(&mut self, session_id: u32) {
        if let Some(keys) = self.held_keys.remove(&session_id) {
            for (vk, extended) in keys {
                let scan = self
                    .held_scans
                    .remove(&(session_id, vk, extended))
                    .unwrap_or(0);
                self.backend.send_key(vk, scan, false, extended);
            }
        }
        if let Some(btns) = self.held_buttons.remove(&session_id) {
            for btn in btns {
                self.backend.send_mouse_button(btn, false);
            }
        }
    }

    pub fn zero_all(&mut self) {
        let sids: Vec<u32> = self
            .held_keys
            .keys()
            .chain(self.held_buttons.keys())
            .copied()
            .collect();
        for sid in sids {
            self.zero_session(sid);
        }
    }
}

/// Global Host Panic Hotkey (`Ctrl+Alt+Shift+Backspace`) listener thread.
pub struct GlobalPanicHotkey {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl GlobalPanicHotkey {
    pub fn start(on_trigger: Sender<()>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let thread = std::thread::spawn(move || unsafe {
            let hotkey_id = 0x524D;
            let registered = RegisterHotKey(
                None::<HWND>,
                hotkey_id,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                VK_BACK.0 as u32,
            )
            .is_ok();
            let mut msg = MSG::default();
            while !stop_bg.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == hotkey_id {
                        let _ = on_trigger.send(());
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if registered {
                let _ = UnregisterHotKey(None::<HWND>, hotkey_id);
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for GlobalPanicHotkey {
    fn drop(&mut self) {
        self.stop();
    }
}
