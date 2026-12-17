use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::time::{Duration, Instant};

use remoaster_proto::{DEFAULT_DISCOVERY_PORT, LanBeacon};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::watch;

use crate::error::NetError;

#[derive(Debug, Clone)]
pub struct DiscoveredRoom {
    pub addr: SocketAddr,
    pub beacon: LanBeacon,
    pub last_seen: Instant,
}

pub fn create_discovery_socket(port: u16) -> Result<UdpSocket, NetError> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_broadcast(true)?;
    sock.set_nonblocking(true)?;
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    sock.bind(&bind_addr.into())?;
    let std_sock: StdUdpSocket = sock.into();
    Ok(UdpSocket::from_std(std_sock)?)
}

pub async fn run_lan_broadcaster(
    beacon_rx: watch::Receiver<Option<LanBeacon>>,
    discovery_port: u16,
    mut stop_rx: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), NetError> {
    let sock = create_discovery_socket(0)?;
    let target = SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), discovery_port);
    let mut interval = tokio::time::interval(Duration::from_millis(1200));

    loop {
        tokio::select! {
            _ = &mut stop_rx => break,
            _ = interval.tick() => {
                let bytes_opt = beacon_rx.borrow().as_ref().and_then(|b| b.encode().ok());
                if let Some(bytes) = bytes_opt {
                    let _ = sock.send_to(&bytes, target).await;
                }
            }
        }
    }
    Ok(())
}

/// Scans the LAN for active Remoaster hosts for `scan_duration` (or until cancelled).
pub async fn scan_lan_rooms(
    discovery_port: u16,
    scan_duration: Duration,
) -> Result<Vec<DiscoveredRoom>, NetError> {
    let sock = create_discovery_socket(discovery_port)?;
    let mut rooms: HashMap<String, DiscoveredRoom> = HashMap::new();
    let mut buf = [0u8; 1500];
    let deadline = tokio::time::Instant::now() + scan_duration;

    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let rem = deadline - now;
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, src))) => {
                if let Ok(beacon) = LanBeacon::decode(&buf[..n]) {
                    let stream_addr = SocketAddr::new(src.ip(), beacon.stream_port);
                    let key = format!("{stream_addr}-{}", beacon.pubkey_fingerprint);
                    rooms.insert(
                        key,
                        DiscoveredRoom {
                            addr: stream_addr,
                            beacon,
                            last_seen: Instant::now(),
                        },
                    );
                }
            }
            Ok(Err(e)) => return Err(NetError::Io(e)),
            Err(_) => break,
        }
    }

    let mut out: Vec<DiscoveredRoom> = rooms.into_values().collect();
    out.sort_by(|a, b| a.beacon.room_name.cmp(&b.beacon.room_name));
    Ok(out)
}

pub fn default_discovery_port() -> u16 {
    DEFAULT_DISCOVERY_PORT
}
