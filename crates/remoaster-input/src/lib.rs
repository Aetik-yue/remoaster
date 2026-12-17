pub mod error;
pub mod guest_xinput;
pub mod kbm_guard;
pub mod keymap;
pub mod seat;
pub mod vigem;

pub use error::InputError;
pub use guest_xinput::{enumerate_connected_xinput_indices, poll_xinput_gamepad, set_xinput_rumble};
pub use kbm_guard::{
    CaptureBounds, GlobalPanicHotkey, HostKbmInjector, KbmBackend, Win32SendInputBackend,
    current_virtual_desktop_bounds, is_dangerous_shortcut, map_normalized_to_virtual_desktop,
};
pub use keymap::{KeyboardGamepadMap, KeyboardGamepadMapper};
pub use seat::{SeatManager, SeatStatus};
pub use vigem::{RumbleEvent, VigemDriverStatus, VirtualPadManager, probe_vigem_driver, to_xgamepad};
