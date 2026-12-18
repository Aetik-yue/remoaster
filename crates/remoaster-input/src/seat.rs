use std::collections::HashMap;
use std::time::{Duration, Instant};

use remoaster_proto::SeatId;
use serde::{Deserialize, Serialize};

const SEAT_RESERVE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeatStatus {
    pub seat: SeatId,
    pub occupied_by_host: bool,
    pub guest_session_id: Option<u32>,
    pub guest_nickname: Option<String>,
    pub allow_keyboard: bool,
    pub allow_mouse: bool,
}

#[derive(Debug, Clone)]
struct GuestSlotEntry {
    session_id: u32,
    pubkey: [u8; 32],
    nickname: String,
    seat: SeatId,
    allow_keyboard: bool,
    allow_mouse: bool,
}

#[derive(Debug)]
struct ReservedSeat {
    seat: SeatId,
    expires_at: Instant,
}

/// Manages P1..P4 seat assignment, Host P1 reservation, 60-second disconnect retention,
/// and per-guest keyboard/mouse permissions.
#[derive(Debug)]
pub struct SeatManager {
    host_occupies_p1: bool,
    guests_by_session: HashMap<u32, GuestSlotEntry>,
    reserved_by_pubkey: HashMap<[u8; 32], ReservedSeat>,
}

impl SeatManager {
    pub fn new(host_occupies_p1: bool) -> Self {
        Self {
            host_occupies_p1,
            guests_by_session: HashMap::new(),
            reserved_by_pubkey: HashMap::new(),
        }
    }

    pub fn set_host_occupies_p1(
        &mut self,
        occupies: bool,
        now: Instant,
    ) -> Result<Option<(u32, SeatId, SeatId)>, String> {
        self.prune_expired(now);
        if !occupies {
            self.host_occupies_p1 = false;
            return Ok(None);
        }
        if self.host_occupies_p1 {
            return Ok(None);
        }

        if let Some(p1_guest_sid) = self.session_for_seat(SeatId::Seat1) {
            let target = [SeatId::Seat2, SeatId::Seat3, SeatId::Seat4]
                .into_iter()
                .find(|&s| !self.is_seat_taken(s))
                .or_else(|| {
                    [SeatId::Seat2, SeatId::Seat3, SeatId::Seat4]
                        .into_iter()
                        .find(|&s| self.session_for_seat(s).is_none())
                });

            let Some(new_seat) = target else {
                return Err(
                    "P2～P4 席位已全部被在线好友占用，无法收回 P1，请先移出一位好友或调整席位"
                        .into(),
                );
            };

            self.release_reserved_seat(new_seat);
            self.release_reserved_seat(SeatId::Seat1);
            if let Some(entry) = self.guests_by_session.get_mut(&p1_guest_sid) {
                entry.seat = new_seat;
            }
            self.host_occupies_p1 = true;
            return Ok(Some((p1_guest_sid, SeatId::Seat1, new_seat)));
        }

        if let Some((reserved_pk, expires_at)) = self
            .reserved_by_pubkey
            .iter()
            .find(|(_, r)| r.seat == SeatId::Seat1)
            .map(|(pk, r)| (*pk, r.expires_at))
        {
            self.reserved_by_pubkey.remove(&reserved_pk);
            if let Some(fallback_seat) = [SeatId::Seat2, SeatId::Seat3, SeatId::Seat4]
                .into_iter()
                .find(|&s| !self.is_seat_taken(s))
            {
                self.reserved_by_pubkey.insert(
                    reserved_pk,
                    ReservedSeat {
                        seat: fallback_seat,
                        expires_at,
                    },
                );
            }
        }

        self.host_occupies_p1 = true;
        Ok(None)
    }

    pub fn host_occupies_p1(&self) -> bool {
        self.host_occupies_p1
    }

    fn is_seat_taken(&self, seat: SeatId) -> bool {
        if self.host_occupies_p1 && seat == SeatId::Seat1 {
            return true;
        }
        self.guests_by_session.values().any(|g| g.seat == seat)
            || self.reserved_by_pubkey.values().any(|r| r.seat == seat)
    }

    pub fn assign_guest(
        &mut self,
        session_id: u32,
        pubkey: [u8; 32],
        nickname: String,
        now: Instant,
    ) -> Option<SeatId> {
        self.prune_expired(now);

        let preferred = self
            .reserved_by_pubkey
            .remove(&pubkey)
            .filter(|r| r.expires_at > now)
            .map(|r| r.seat)
            .filter(|&s| !self.is_seat_taken(s));

        let chosen = preferred.or_else(|| {
            SeatId::ALL
                .into_iter()
                .find(|&seat| !self.is_seat_taken(seat))
        })?;

        self.guests_by_session.insert(
            session_id,
            GuestSlotEntry {
                session_id,
                pubkey,
                nickname,
                seat: chosen,
                allow_keyboard: false,
                allow_mouse: false,
            },
        );
        Some(chosen)
    }

    pub fn reassign_seat(
        &mut self,
        session_id: u32,
        target_seat: SeatId,
    ) -> Option<(SeatId, SeatId)> {
        if self.host_occupies_p1 && target_seat == SeatId::Seat1 {
            return None;
        }
        let current_seat = self.guests_by_session.get(&session_id)?.seat;
        if current_seat == target_seat {
            return Some((current_seat, target_seat));
        }
        if let Some(other_sid) = self
            .guests_by_session
            .values()
            .find(|g| g.seat == target_seat)
            .map(|g| g.session_id)
            && let Some(other) = self.guests_by_session.get_mut(&other_sid) {
                other.seat = current_seat;
            } else {
                self.release_reserved_seat(target_seat);
            }
        if let Some(me) = self.guests_by_session.get_mut(&session_id) {
            me.seat = target_seat;
        }
        Some((current_seat, target_seat))
    }

    pub fn disconnect_guest(&mut self, session_id: u32, preserve_seat: bool, now: Instant) -> Option<SeatId> {
        let entry = self.guests_by_session.remove(&session_id)?;
        if preserve_seat {
            self.reserved_by_pubkey.insert(
                entry.pubkey,
                ReservedSeat {
                    seat: entry.seat,
                    expires_at: now + SEAT_RESERVE_TTL,
                },
            );
        } else {
            self.reserved_by_pubkey.remove(&entry.pubkey);
        }
        Some(entry.seat)
    }

    pub fn release_reserved_seat(&mut self, seat: SeatId) {
        self.reserved_by_pubkey.retain(|_, r| r.seat != seat);
    }

    pub fn set_permissions(
        &mut self,
        session_id: u32,
        allow_keyboard: bool,
        allow_mouse: bool,
    ) -> Option<(bool, bool)> {
        let g = self.guests_by_session.get_mut(&session_id)?;
        let revoked_k = g.allow_keyboard && !allow_keyboard;
        let revoked_m = g.allow_mouse && !allow_mouse;
        g.allow_keyboard = allow_keyboard;
        g.allow_mouse = allow_mouse;
        Some((revoked_k, revoked_m))
    }

    pub fn revoke_all_kbm(&mut self) -> Vec<u32> {
        let mut changed = Vec::new();
        for g in self.guests_by_session.values_mut() {
            if g.allow_keyboard || g.allow_mouse {
                g.allow_keyboard = false;
                g.allow_mouse = false;
                changed.push(g.session_id);
            }
        }
        changed
    }

    pub fn guest_seat(&self, session_id: u32) -> Option<SeatId> {
        self.guests_by_session.get(&session_id).map(|g| g.seat)
    }

    pub fn session_for_seat(&self, seat: SeatId) -> Option<u32> {
        self.guests_by_session
            .values()
            .find(|g| g.seat == seat)
            .map(|g| g.session_id)
    }

    pub fn session_for_pubkey(&self, pubkey: &[u8; 32]) -> Option<u32> {
        self.guests_by_session
            .values()
            .find(|g| &g.pubkey == pubkey)
            .map(|g| g.session_id)
    }

    pub fn guest_permissions(&self, session_id: u32) -> (bool, bool) {
        self.guests_by_session
            .get(&session_id)
            .map_or((false, false), |g| (g.allow_keyboard, g.allow_mouse))
    }

    pub fn snapshot(&self) -> Vec<SeatStatus> {
        SeatId::ALL
            .into_iter()
            .map(|seat| {
                let occupied_by_host = self.host_occupies_p1 && seat == SeatId::Seat1;
                let guest = self.guests_by_session.values().find(|g| g.seat == seat);
                SeatStatus {
                    seat,
                    occupied_by_host,
                    guest_session_id: guest.map(|g| g.session_id),
                    guest_nickname: guest.map(|g| g.nickname.clone()),
                    allow_keyboard: guest.is_some_and(|g| g.allow_keyboard),
                    allow_mouse: guest.is_some_and(|g| g.allow_mouse),
                }
            })
            .collect()
    }

    fn prune_expired(&mut self, now: Instant) {
        self.reserved_by_pubkey.retain(|_, r| r.expires_at > now);
    }
}
