use std::collections::HashSet;

use remoaster_proto::{GamepadState, KeyEvent, gamepad_bits};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardGamepadMap {
    pub ls_up: u16,
    pub ls_down: u16,
    pub ls_left: u16,
    pub ls_right: u16,
    pub rs_up: u16,
    pub rs_down: u16,
    pub rs_left: u16,
    pub rs_right: u16,
    pub dpad_up: u16,
    pub dpad_down: u16,
    pub dpad_left: u16,
    pub dpad_right: u16,
    pub btn_a: u16,
    pub btn_b: u16,
    pub btn_x: u16,
    pub btn_y: u16,
    pub btn_lb: u16,
    pub btn_rb: u16,
    pub btn_lt: u16,
    pub btn_rt: u16,
    pub btn_start: u16,
    pub btn_back: u16,
}

impl Default for KeyboardGamepadMap {
    fn default() -> Self {
        Self {
            ls_up: b'W' as u16,
            ls_down: b'S' as u16,
            ls_left: b'A' as u16,
            ls_right: b'D' as u16,
            rs_up: 0x26,    // VK_UP
            rs_down: 0x28,  // VK_DOWN
            rs_left: 0x25,  // VK_LEFT
            rs_right: 0x27, // VK_RIGHT
            dpad_up: b'1' as u16,
            dpad_down: b'2' as u16,
            dpad_left: b'3' as u16,
            dpad_right: b'4' as u16,
            btn_a: 0x20,       // VK_SPACE
            btn_b: b'K' as u16,
            btn_x: b'J' as u16,
            btn_y: b'L' as u16,
            btn_lb: b'Q' as u16,
            btn_rb: b'E' as u16,
            btn_lt: 0xA0,      // VK_LSHIFT (or generic VK_SHIFT handled below)
            btn_rt: b'F' as u16,
            btn_start: 0x0D,   // VK_RETURN
            btn_back: 0x08,    // VK_BACK
        }
    }
}

/// Converts Guest keyboard events into a normalized Xbox 360 `GamepadState`.
#[derive(Debug, Default)]
pub struct KeyboardGamepadMapper {
    pub map: KeyboardGamepadMap,
    held_vks: HashSet<u16>,
    last_state: GamepadState,
}

impl KeyboardGamepadMapper {
    pub fn new(map: KeyboardGamepadMap) -> Self {
        Self {
            map,
            held_vks: HashSet::new(),
            last_state: GamepadState::zeroed(),
        }
    }

    pub fn set_map(&mut self, map: KeyboardGamepadMap) {
        self.map = map;
        self.reset();
    }

    pub fn reset(&mut self) -> GamepadState {
        self.held_vks.clear();
        self.last_state = GamepadState::zeroed();
        self.last_state
    }

    pub fn on_key(&mut self, ev: KeyEvent) -> Option<GamepadState> {
        // Normalize VK_SHIFT (0x10) / VK_LSHIFT (0xA0) / VK_RSHIFT (0xA1) if user mapped generic or left
        let vk = normalize_vk(ev.vk, &self.map);
        if ev.pressed {
            self.held_vks.insert(vk);
        } else {
            self.held_vks.remove(&vk);
        }

        let next = self.compute_state();
        if next != self.last_state {
            self.last_state = next;
            Some(next)
        } else {
            None
        }
    }

    pub fn current_state(&self) -> GamepadState {
        self.last_state
    }

    fn down(&self, vk: u16) -> bool {
        self.held_vks.contains(&vk)
    }

    fn compute_state(&self) -> GamepadState {
        let mut buttons = 0u16;
        if self.down(self.map.dpad_up) {
            buttons |= gamepad_bits::DPAD_UP;
        }
        if self.down(self.map.dpad_down) {
            buttons |= gamepad_bits::DPAD_DOWN;
        }
        if self.down(self.map.dpad_left) {
            buttons |= gamepad_bits::DPAD_LEFT;
        }
        if self.down(self.map.dpad_right) {
            buttons |= gamepad_bits::DPAD_RIGHT;
        }
        if self.down(self.map.btn_a) {
            buttons |= gamepad_bits::A;
        }
        if self.down(self.map.btn_b) {
            buttons |= gamepad_bits::B;
        }
        if self.down(self.map.btn_x) {
            buttons |= gamepad_bits::X;
        }
        if self.down(self.map.btn_y) {
            buttons |= gamepad_bits::Y;
        }
        if self.down(self.map.btn_lb) {
            buttons |= gamepad_bits::LEFT_SHOULDER;
        }
        if self.down(self.map.btn_rb) {
            buttons |= gamepad_bits::RIGHT_SHOULDER;
        }
        if self.down(self.map.btn_start) {
            buttons |= gamepad_bits::START;
        }
        if self.down(self.map.btn_back) {
            buttons |= gamepad_bits::BACK;
        }

        let (thumb_lx, thumb_ly) = stick_from_directions(
            self.down(self.map.ls_left),
            self.down(self.map.ls_right),
            self.down(self.map.ls_up),
            self.down(self.map.ls_down),
        );
        let (thumb_rx, thumb_ry) = stick_from_directions(
            self.down(self.map.rs_left),
            self.down(self.map.rs_right),
            self.down(self.map.rs_up),
            self.down(self.map.rs_down),
        );

        let left_trigger = if self.down(self.map.btn_lt) { 255 } else { 0 };
        let right_trigger = if self.down(self.map.btn_rt) { 255 } else { 0 };

        GamepadState {
            buttons,
            left_trigger,
            right_trigger,
            thumb_lx,
            thumb_ly,
            thumb_rx,
            thumb_ry,
        }
    }
}

fn normalize_vk(vk: u16, map: &KeyboardGamepadMap) -> u16 {
    if vk == 0x10 && (map.btn_lt == 0xA0 || map.btn_rt == 0xA0) {
        0xA0
    } else if vk == 0x11 && (map.btn_lt == 0xA2 || map.btn_rt == 0xA2) {
        0xA2
    } else {
        vk
    }
}

fn stick_from_directions(left: bool, right: bool, up: bool, down: bool) -> (i16, i16) {
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    if left {
        x -= 1.0;
    }
    if right {
        x += 1.0;
    }
    if up {
        y += 1.0;
    }
    if down {
        y -= 1.0;
    }
    let mag = (x * x + y * y).sqrt();
    if mag > 1.0 {
        x /= mag;
        y /= mag;
    }
    let sx = (x * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
    let sy = (y * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
    (sx, sy)
}
