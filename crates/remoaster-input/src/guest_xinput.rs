use remoaster_proto::GamepadState;
use windows::Win32::UI::Input::XboxController::{
    XINPUT_STATE, XINPUT_VIBRATION, XInputGetState, XInputSetState,
};

pub fn enumerate_connected_xinput_indices() -> Vec<u32> {
    let mut connected = Vec::new();
    for idx in 0..4u32 {
        let mut state = XINPUT_STATE::default();
        let err = unsafe { XInputGetState(idx, &mut state) };
        if err == 0 {
            connected.push(idx);
        }
    }
    connected
}

pub fn poll_xinput_gamepad(index: u32) -> Option<GamepadState> {
    if index >= 4 {
        return None;
    }
    let mut state = XINPUT_STATE::default();
    let err = unsafe { XInputGetState(index, &mut state) };
    if err != 0 {
        return None;
    }
    let gp = state.Gamepad;
    Some(GamepadState {
        buttons: gp.wButtons.0,
        left_trigger: gp.bLeftTrigger,
        right_trigger: gp.bRightTrigger,
        thumb_lx: gp.sThumbLX,
        thumb_ly: gp.sThumbLY,
        thumb_rx: gp.sThumbRX,
        thumb_ry: gp.sThumbRY,
    })
}

pub fn set_xinput_rumble(index: u32, large_motor: u8, small_motor: u8) {
    if index >= 4 {
        return;
    }
    let vib = XINPUT_VIBRATION {
        wLeftMotorSpeed: (large_motor as u16) * 257,
        wRightMotorSpeed: (small_motor as u16) * 257,
    };
    unsafe {
        let _ = XInputSetState(index, &vib);
    }
}
