use std::time::{Duration, Instant};

use remoaster_input::{
    CaptureBounds, HostKbmInjector, KbmBackend, KeyboardGamepadMap, KeyboardGamepadMapper,
    SeatManager, VirtualPadManager, map_normalized_to_virtual_desktop, probe_vigem_driver,
};
use remoaster_proto::{
    GamepadState, KeyEvent, MouseButton, MouseEventKind, NormalizedRect, SeatId, gamepad_bits,
};

#[derive(Default)]
struct RecordingBackend {
    keys: Vec<(u16, bool)>,
    mouse_abs: Vec<(i32, i32)>,
    mouse_rel: Vec<(i32, i32)>,
    mouse_btns: Vec<(MouseButton, bool)>,
    wheels: Vec<i16>,
}

impl KbmBackend for RecordingBackend {
    fn send_key(&mut self, vk: u16, _scan_code: u16, pressed: bool, _extended: bool) {
        self.keys.push((vk, pressed));
    }

    fn send_mouse_abs(&mut self, abs_x: i32, abs_y: i32) {
        self.mouse_abs.push((abs_x, abs_y));
    }

    fn send_mouse_rel(&mut self, dx: i32, dy: i32) {
        self.mouse_rel.push((dx, dy));
    }

    fn send_mouse_button(&mut self, button: MouseButton, pressed: bool) {
        self.mouse_btns.push((button, pressed));
    }

    fn send_mouse_wheel(&mut self, delta_y: i16) {
        self.wheels.push(delta_y);
    }
}

#[test]
fn seat_manager_allocation_retention_and_swap() {
    let t0 = Instant::now();
    let mut mgr = SeatManager::new(true); // Host holds P1

    let pk_a = [1u8; 32];
    let pk_b = [2u8; 32];
    let pk_c = [3u8; 32];

    assert_eq!(mgr.assign_guest(10, pk_a, "Alice".into(), t0), Some(SeatId::Seat2));
    assert_eq!(mgr.assign_guest(11, pk_b, "Bob".into(), t0), Some(SeatId::Seat3));

    // Alice disconnects -> reserved for 60s
    assert_eq!(mgr.disconnect_guest(10, true, t0 + Duration::from_secs(5)), Some(SeatId::Seat2));

    // Charlie connects while Alice's seat is reserved -> gets Seat4 instead of stealing Seat2
    assert_eq!(mgr.assign_guest(12, pk_c, "Charlie".into(), t0 + Duration::from_secs(10)), Some(SeatId::Seat4));

    // Alice reconnects within 60s -> reclaims Seat2!
    assert_eq!(mgr.assign_guest(13, pk_a, "Alice".into(), t0 + Duration::from_secs(20)), Some(SeatId::Seat2));

    // Swap Alice (Seat2) and Bob (Seat3)
    assert_eq!(mgr.reassign_seat(13, SeatId::Seat3), Some((SeatId::Seat2, SeatId::Seat3)));
    assert_eq!(mgr.guest_seat(13), Some(SeatId::Seat3));
    assert_eq!(mgr.guest_seat(11), Some(SeatId::Seat2));
}

#[test]
fn seat_manager_host_p1_reclaim_relocates_or_rejects_cleanly() {
    let t0 = Instant::now();
    let mut mgr = SeatManager::new(false);

    let pk1 = [11u8; 32];
    let pk2 = [12u8; 32];
    let pk3 = [13u8; 32];
    let pk4 = [14u8; 32];

    assert_eq!(mgr.assign_guest(1, pk1, "P1Guest".into(), t0), Some(SeatId::Seat1));
    // Reclaiming P1 moves existing guest from P1 -> P2 with single ownership
    let moved = mgr.set_host_occupies_p1(true, t0).unwrap();
    assert_eq!(moved, Some((1, SeatId::Seat1, SeatId::Seat2)));
    assert!(mgr.host_occupies_p1());
    assert_eq!(mgr.guest_seat(1), Some(SeatId::Seat2));
    let snap = mgr.snapshot();
    assert!(snap[0].occupied_by_host && snap[0].guest_session_id.is_none());
    assert!(!snap[1].occupied_by_host && snap[1].guest_session_id == Some(1));

    // Release P1, fill all 4 seats with active guests -> reclaiming P1 must be rejected cleanly
    assert_eq!(mgr.set_host_occupies_p1(false, t0).unwrap(), None);
    assert_eq!(mgr.assign_guest(2, pk2, "G2".into(), t0), Some(SeatId::Seat1));
    assert_eq!(mgr.assign_guest(3, pk3, "G3".into(), t0), Some(SeatId::Seat3));
    assert_eq!(mgr.assign_guest(4, pk4, "G4".into(), t0), Some(SeatId::Seat4));
    assert!(mgr.set_host_occupies_p1(true, t0).is_err());
    assert!(!mgr.host_occupies_p1());
    assert_eq!(mgr.guest_seat(2), Some(SeatId::Seat1));
}

#[test]
fn keyboard_gamepad_mapper_normalizes_diagonals_and_resets() {
    let mut mapper = KeyboardGamepadMapper::new(KeyboardGamepadMap::default());
    // Press W + D simultaneously -> diagonal length should be normalized (~23170 instead of 32767)
    mapper.on_key(KeyEvent { vk: b'W' as u16, scan_code: 0, pressed: true, extended: false });
    let st = mapper
        .on_key(KeyEvent { vk: b'D' as u16, scan_code: 0, pressed: true, extended: false })
        .unwrap();
    assert!(st.thumb_lx > 22000 && st.thumb_lx < 24000);
    assert!(st.thumb_ly > 22000 && st.thumb_ly < 24000);

    // Space -> A button
    let st2 = mapper
        .on_key(KeyEvent { vk: 0x20, scan_code: 0, pressed: true, extended: false })
        .unwrap();
    assert_ne!(st2.buttons & gamepad_bits::A, 0);

    // Focus loss -> full zero
    let zeroed = mapper.reset();
    assert_eq!(zeroed, GamepadState::zeroed());
}

#[test]
fn kbm_guard_blocks_dangerous_hotkeys_and_enforces_zero_out() {
    let mut inj = HostKbmInjector::with_backend(RecordingBackend::default());

    // 1. Disabled permission ignores keys
    inj.inject_keyboard(1, false, &[KeyEvent { vk: b'W' as u16, scan_code: 0, pressed: true, extended: false }]);
    assert!(inj.backend().keys.is_empty());

    // 2. Enabled permission allows W, blocks Win key, Alt+F4, Ctrl+Shift+Esc
    inj.inject_keyboard(1, true, &[
        KeyEvent { vk: b'W' as u16, scan_code: 0, pressed: true, extended: false },
        KeyEvent { vk: 0x5B, scan_code: 0, pressed: true, extended: true }, // LWIN
        KeyEvent { vk: 0x12, scan_code: 0, pressed: true, extended: false }, // ALT down
        KeyEvent { vk: 0x73, scan_code: 0, pressed: true, extended: false }, // F4 while ALT down -> blocked!
    ]);
    assert_eq!(inj.backend().keys, vec![(b'W' as u16, true), (0x12, true)]);

    // Press left mouse button
    let bounds = CaptureBounds { left: 0, top: 0, width: 1920, height: 1080 };
    inj.inject_mouse(
        1,
        true,
        MouseEventKind::Button { button: MouseButton::Left, pressed: true },
        NormalizedRect::default(),
        bounds,
        bounds,
    );

    // 3. Zero-Out releases both W, ALT, and Left mouse button
    inj.zero_session(1);
    let ups: Vec<u16> = inj.backend().keys.iter().filter(|(_, p)| !p).map(|(vk, _)| *vk).collect();
    assert!(ups.contains(&(b'W' as u16)));
    assert!(ups.contains(&0x12));
    assert!(inj.backend().mouse_btns.contains(&(MouseButton::Left, false)));
}

#[test]
fn letterbox_mouse_coord_mapping() {
    // 16:10 content centered inside 16:9 stream: x in [0.0625 .. 0.9375]
    let content = NormalizedRect { x: 0.0625, y: 0.0, width: 0.875, height: 1.0 };
    let bounds = CaptureBounds { left: 0, top: 0, width: 1920, height: 1200 };
    // Normalized x = 0.0625 (left edge of game viewport) -> virtual x = 0
    let (vx0, _) = map_normalized_to_virtual_desktop(0.0625, 0.5, content, bounds, bounds);
    assert_eq!(vx0, 0);
    // Normalized x = 0.5 (center) -> virtual x ~ 32768
    let (vx_mid, vy_mid) = map_normalized_to_virtual_desktop(0.5, 0.5, content, bounds, bounds);
    assert!((vx_mid - 32768).abs() <= 2);
    assert!((vy_mid - 32768).abs() <= 2);
}

#[test]
fn live_vigembus_virtual_controller_lifecycle() {
    let status = probe_vigem_driver();
    println!("ViGEmBus status: {status:?}");
    if !status.installed {
        return;
    }

    let (tx, _rx) = std::sync::mpsc::channel();
    let mut pads = VirtualPadManager::connect(Some(tx)).unwrap();
    let idx = pads.attach_seat(SeatId::Seat2).unwrap();
    println!("Virtual Seat2 XInput index: {idx:?}");

    pads.update_seat(
        SeatId::Seat2,
        GamepadState {
            buttons: gamepad_bits::A | gamepad_bits::START,
            left_trigger: 200,
            thumb_lx: 15000,
            ..GamepadState::zeroed()
        },
    )
    .unwrap();
    pads.zero_seat(SeatId::Seat2);
    pads.detach_seat(SeatId::Seat2);
}
