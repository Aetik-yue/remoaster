pub mod guest;
pub mod host;
pub mod types;

use std::time::Duration;

use remoaster_net::{default_discovery_port, scan_lan_rooms};
use types::DiscoveredRoomDto;

pub use guest::{
    GuestSessionHandle, prepare_guest_stun_join, prepare_guest_stun_join_with_keypair,
    start_guest_direct, start_guest_direct_with_keypair, start_guest_direct_with_options,
    start_guest_with_prepared,
};
pub use host::{HostSessionHandle, start_host_session, validate_host_config};
pub use types::{
    AudioSourceConfig, CaptureSourceConfig, DiscoveredRoomDto as LanRoomInfo, GuestJoinConfig,
    GuestStatusSnapshot, HostConfig, HostStatusSnapshot, QualityPreset, SeatSnapshot,
    SessionError, SessionEvent, StunJoinPrepResult,
};

pub async fn discover_lan_rooms(scan_ms: u64) -> Result<Vec<DiscoveredRoomDto>, SessionError> {
    let rooms = scan_lan_rooms(default_discovery_port(), Duration::from_millis(scan_ms)).await?;
    Ok(rooms
        .into_iter()
        .map(|r| DiscoveredRoomDto {
            addr: r.addr.to_string(),
            room_name: r.beacon.room_name,
            host_name: r.beacon.host_name,
            requires_pin: r.beacon.requires_pin,
            occupied_seats: r.beacon.occupied_seats,
            max_seats: r.beacon.max_seats,
        })
        .collect())
}
