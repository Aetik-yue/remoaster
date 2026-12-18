use blake2::{Blake2s256, Digest};
use snow::{Builder, HandshakeState, StatelessTransportState};

use crate::error::NetError;

const NOISE_PATTERN_OPEN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const NOISE_PATTERN_PSK: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";

#[derive(Clone)]
pub struct PeerKeypair {
    pub public: [u8; 32],
    pub private: [u8; 32],
}

impl std::fmt::Debug for PeerKeypair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerKeypair")
            .field("public_hex", &self.fingerprint())
            .finish()
    }
}

impl PeerKeypair {
    pub fn generate() -> Result<Self, NetError> {
        let params = NOISE_PATTERN_OPEN.parse()?;
        let kp = Builder::new(params).generate_keypair()?;
        let mut public = [0u8; 32];
        let mut private = [0u8; 32];
        public.copy_from_slice(&kp.public);
        private.copy_from_slice(&kp.private);
        Ok(Self { public, private })
    }

    pub fn fingerprint(&self) -> String {
        format!(
            "{:02x}{:02x}{:02x}{:02x}",
            self.public[0], self.public[1], self.public[2], self.public[3]
        )
    }
}

pub fn derive_pin_psk(host_nonce: &[u8; 16], pin: &str) -> [u8; 32] {
    let mut hasher = Blake2s256::new();
    hasher.update(b"remoaster-pin-psk-v1");
    hasher.update(host_nonce);
    hasher.update(pin.trim().as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

pub fn build_handshake(
    is_initiator: bool,
    keypair: &PeerKeypair,
    psk: Option<[u8; 32]>,
) -> Result<HandshakeState, NetError> {
    let pattern = if psk.is_some() {
        NOISE_PATTERN_PSK
    } else {
        NOISE_PATTERN_OPEN
    };
    let mut builder = Builder::new(pattern.parse()?).local_private_key(&keypair.private)?;
    if let Some(ref key) = psk {
        builder = builder.psk(3, key)?;
    }
    let state = if is_initiator {
        builder.build_initiator()?
    } else {
        builder.build_responder()?
    };
    Ok(state)
}

/// Sliding 512-packet anti-replay window safe under bursty keyframe UDP reordering and packet loss.
#[derive(Debug, Default)]
pub struct ReplayWindow {
    highest: u64,
    bitmap: [u64; 8],
    initialized: bool,
}

impl ReplayWindow {
    const WINDOW_BITS: u64 = 512;

    fn get_bit(&self, diff: u64) -> bool {
        let word = (diff / 64) as usize;
        let bit = diff % 64;
        (self.bitmap[word] & (1u64 << bit)) != 0
    }

    fn set_bit(&mut self, diff: u64) {
        let word = (diff / 64) as usize;
        let bit = diff % 64;
        self.bitmap[word] |= 1u64 << bit;
    }

    fn shift_left(&mut self, shift: u64) {
        if shift >= Self::WINDOW_BITS {
            self.bitmap = [0u64; 8];
            return;
        }
        let word_shift = (shift / 64) as usize;
        let bit_shift = (shift % 64) as u32;
        let mut next = [0u64; 8];
        for dst in word_shift..8 {
            let src = dst - word_shift;
            next[dst] |= self.bitmap[src] << bit_shift;
            if bit_shift > 0 && src > 0 {
                next[dst] |= self.bitmap[src - 1] >> (64 - bit_shift);
            }
        }
        self.bitmap = next;
    }

    pub fn check_and_accept(&mut self, counter: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.highest = counter;
            self.bitmap = [0u64; 8];
            self.bitmap[0] = 1;
            return true;
        }
        if counter > self.highest {
            let shift = counter - self.highest;
            self.shift_left(shift);
            self.highest = counter;
            self.bitmap[0] |= 1;
            true
        } else {
            let diff = self.highest - counter;
            if diff >= Self::WINDOW_BITS {
                return false;
            }
            if self.get_bit(diff) {
                return false;
            }
            self.set_bit(diff);
            true
        }
    }
}

pub struct EncryptedChannel {
    transport: StatelessTransportState,
    remote_pubkey: [u8; 32],
    send_counter: u64,
    replay: ReplayWindow,
}

impl EncryptedChannel {
    pub fn from_handshake(hs: HandshakeState) -> Result<Self, NetError> {
        let remote_slice = hs
            .get_remote_static()
            .ok_or_else(|| NetError::Crypto("missing remote static pubkey".into()))?;
        let mut remote_pubkey = [0u8; 32];
        remote_pubkey.copy_from_slice(remote_slice);
        let transport = hs.into_stateless_transport_mode()?;
        Ok(Self {
            transport,
            remote_pubkey,
            send_counter: 0,
            replay: ReplayWindow::default(),
        })
    }

    pub fn remote_pubkey(&self) -> [u8; 32] {
        self.remote_pubkey
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<(u64, Vec<u8>), NetError> {
        let counter = self.send_counter;
        self.send_counter += 1;
        let mut out = vec![0u8; plaintext.len() + 16];
        let len = self.transport.write_message(counter, plaintext, &mut out)?;
        out.truncate(len);
        Ok((counter, out))
    }

    pub fn decrypt(&mut self, counter: u64, ciphertext: &[u8]) -> Result<Vec<u8>, NetError> {
        let mut out = vec![0u8; ciphertext.len()];
        let len = self
            .transport
            .read_message(counter, ciphertext, &mut out)?;
        if !self.replay.check_and_accept(counter) {
            return Err(NetError::Crypto("replayed or stale packet counter".into()));
        }
        out.truncate(len);
        Ok(out)
    }
}
