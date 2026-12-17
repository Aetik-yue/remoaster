use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use remoaster_proto::{GamepadState, SeatId};
use serde::{Deserialize, Serialize};
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};

use crate::error::InputError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VigemDriverStatus {
    pub installed: bool,
    pub message: String,
    pub download_url: String,
}

pub fn probe_vigem_driver() -> VigemDriverStatus {
    let url = "https://github.com/nefarius/ViGEmBus/releases".to_string();
    match Client::connect() {
        Ok(_) => VigemDriverStatus {
            installed: true,
            message: "ViGEmBus 虚拟手柄驱动已就绪".into(),
            download_url: url,
        },
        Err(e) => VigemDriverStatus {
            installed: false,
            message: format!("未检测到 ViGEmBus 驱动（{e:?}），请安装后重启或刷新状态"),
            download_url: url,
        },
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RumbleEvent {
    pub seat: SeatId,
    pub large_motor: u8,
    pub small_motor: u8,
}

struct VirtualSeatDevice {
    target: Xbox360Wired<Client>,
    user_index: Option<u32>,
    _rumble_thread: Option<JoinHandle<()>>,
}

pub struct VirtualPadManager {
    client: Client,
    pads: HashMap<SeatId, VirtualSeatDevice>,
    rumble_tx: Option<Sender<RumbleEvent>>,
}

impl VirtualPadManager {
    pub fn connect(rumble_tx: Option<Sender<RumbleEvent>>) -> Result<Self, InputError> {
        let client =
            Client::connect().map_err(|e| InputError::VigemUnavailable(format!("{e:?}")))?;
        Ok(Self {
            client,
            pads: HashMap::new(),
            rumble_tx,
        })
    }

    pub fn attach_seat(&mut self, seat: SeatId) -> Result<Option<u32>, InputError> {
        if let Some(existing) = self.pads.get(&seat) {
            return Ok(existing.user_index);
        }

        let cloned_client = self
            .client
            .try_clone()
            .map_err(|e| InputError::Vigem(format!("client clone failed: {e:?}")))?;
        let mut target = Xbox360Wired::new(cloned_client, TargetId::XBOX360_WIRED);
        target
            .plugin()
            .map_err(|e| InputError::Vigem(format!("plugin failed: {e:?}")))?;
        target
            .wait_ready()
            .map_err(|e| InputError::Vigem(format!("wait_ready failed: {e:?}")))?;
        let user_index = target.get_user_index().ok();

        let rumble_thread = if let Some(tx) = self.rumble_tx.clone() {
            target.request_notification().ok().map(|req| {
                req.spawn_thread(move |_, notif| {
                    let _ = tx.send(RumbleEvent {
                        seat,
                        large_motor: notif.large_motor,
                        small_motor: notif.small_motor,
                    });
                })
            })
        } else {
            None
        };

        // Ensure initial clean zeroed state
        let _ = target.update(&XGamepad::default());

        self.pads.insert(
            seat,
            VirtualSeatDevice {
                target,
                user_index,
                _rumble_thread: rumble_thread,
            },
        );
        Ok(user_index)
    }

    pub fn update_seat(&mut self, seat: SeatId, state: GamepadState) -> Result<(), InputError> {
        let Some(dev) = self.pads.get_mut(&seat) else {
            return Ok(());
        };
        let report = to_xgamepad(state);
        dev.target
            .update(&report)
            .map_err(|e| InputError::Vigem(format!("update failed: {e:?}")))?;
        Ok(())
    }

    pub fn zero_seat(&mut self, seat: SeatId) {
        if let Some(dev) = self.pads.get_mut(&seat) {
            let _ = dev.target.update(&XGamepad::default());
        }
    }

    pub fn detach_seat(&mut self, seat: SeatId) {
        if let Some(mut dev) = self.pads.remove(&seat) {
            let _ = dev.target.update(&XGamepad::default());
            let _ = dev.target.unplug();
        }
    }

    pub fn detach_all(&mut self) {
        let seats: Vec<SeatId> = self.pads.keys().copied().collect();
        for seat in seats {
            self.detach_seat(seat);
        }
    }
}

impl Drop for VirtualPadManager {
    fn drop(&mut self) {
        self.detach_all();
    }
}

pub fn to_xgamepad(state: GamepadState) -> XGamepad {
    XGamepad {
        buttons: XButtons::from(state.buttons),
        left_trigger: state.left_trigger,
        right_trigger: state.right_trigger,
        thumb_lx: state.thumb_lx,
        thumb_ly: state.thumb_ly,
        thumb_rx: state.thumb_rx,
        thumb_ry: state.thumb_ry,
    }
}
