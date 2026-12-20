pub mod aimd;
pub mod candidates;
pub mod crypto;
pub mod discovery;
pub mod error;
pub mod guest_transport;
pub mod host_transport;
pub mod mux;
pub mod scheduler;
pub mod stun;

pub use aimd::AimdController;
pub use candidates::{
    AnnotatedLocalAddr, collect_annotated_local_addrs, collect_local_candidates, compute_punch_mac,
    derive_relay_credentials, derive_relay_guest_octet, pick_primary_local_ipv4,
};
pub use crypto::{EncryptedChannel, PeerKeypair, ReplayWindow};
pub use discovery::{DiscoveredRoom, default_discovery_port, run_lan_broadcaster, scan_lan_rooms};
pub use error::NetError;
pub use guest_transport::{
    GuestNetEvent, GuestNetHandle, PreparedStunJoin, connect_guest_direct,
    connect_guest_direct_with_keypair, connect_guest_direct_with_options,
    connect_guest_with_prepared, prepare_stun_join, prepare_stun_join_with_keypair,
};
pub use host_transport::{HostNetEvent, HostNetHandle, SessionId, start_host_network};
pub use mux::{MuxReaderGuard, MuxUdpSocket, StunProbeReport};
pub use scheduler::{PopDecision, PriorityScheduler};
pub use stun::{DEFAULT_STUN_SERVERS, build_binding_request, classify_nat, is_stun_packet, parse_binding_response};
