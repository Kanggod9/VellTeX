//! Cryptography for live collaboration.
//!
//! Layers protecting every byte between collaborators:
//!
//! 1. **Transport:** iroh's QUIC connection (TLS 1.3, peers authenticated by their Ed25519 endpoint
//!    key). Every connection between members must have used the hybrid post-quantum key exchange
//!    X25519MLKEM768 ([`require_pq`]); others are closed before anything is sent.
//! 2. **Project keys:** every frame is sealed with XChaCha20-Poly1305 under a key numbered by an
//!    *epoch* written in front of the frame. Epoch 0 is the handshake key from the invite (used
//!    only to say hello and exchange member lists); epochs 1, 2, … are content keys. A new content
//!    key is made whenever a member is removed, so a removed member cannot read anything after
//!    that, even with the old invite.
//! 3. **Key delivery:** a new content key is sent sealed under a key exported from that very TLS
//!    session ([`session_key`]), which only the two endpoints of the connection know.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
/// Content keys kept for frames from members that have not caught up yet.
const KEEP_EPOCHS: usize = 8;

/// Random bytes from the operating system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("operating system random number generator failed");
    b
}

/// rustls crypto provider (aws-lc-rs) offering X25519MLKEM768 first and X25519 second.
///
/// iroh uses one provider for connections to members and to relay servers. Relay servers (n0's
/// included) do not offer the post-quantum group, and only ever carry packets that are end-to-end
/// encrypted between members, so X25519 stays available for them; connections to members are
/// held to X25519MLKEM768 by [`require_pq`].
pub fn pq_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    let mut p = rustls::crypto::aws_lc_rs::default_provider();
    p.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768, rustls::crypto::aws_lc_rs::kx_group::X25519];
    Arc::new(p)
}

/// The key exchange a connection negotiated.
pub fn negotiated_group(conn: &iroh::endpoint::Connection) -> Option<rustls::NamedGroup> {
    conn.handshake_data()?.downcast::<noq_proto::crypto::rustls::HandshakeData>().ok()?.negotiated_key_exchange_group
}

/// Refuse a member connection that did not use the hybrid post-quantum key exchange.
pub fn require_pq(conn: &iroh::endpoint::Connection) -> anyhow::Result<()> {
    match negotiated_group(conn) {
        Some(rustls::NamedGroup::X25519MLKEM768) => Ok(()),
        other => anyhow::bail!("the connection did not use the post-quantum key exchange ({other:?})"),
    }
}

fn aad(share_id: &[u8], epoch: u64) -> Vec<u8> {
    let mut a = format!("velltex-collab-v{}/", super::proto::PROTOCOL_VERSION).into_bytes();
    a.extend_from_slice(share_id);
    a.extend_from_slice(&epoch.to_be_bytes());
    a
}

/// The keys of one shared project, by epoch.
#[derive(Clone)]
pub struct Keys {
    share_id: Vec<u8>,
    keys: BTreeMap<u64, [u8; KEY_LEN]>,
}

impl Keys {
    /// `handshake` is epoch 0; `content` are epochs ≥ 1.
    pub fn new(share_id: &[u8], handshake: [u8; KEY_LEN], content: &BTreeMap<u64, [u8; KEY_LEN]>) -> Keys {
        let mut keys = content.clone();
        keys.insert(0, handshake);
        let mut k = Keys { share_id: share_id.to_vec(), keys };
        k.prune();
        k
    }

    fn prune(&mut self) {
        while self.keys.len() > KEEP_EPOCHS + 1 {
            let oldest = *self.keys.keys().find(|e| **e != 0).expect("more than one key");
            self.keys.remove(&oldest);
        }
    }

    /// Current content epoch (0 if this computer has no content key yet).
    pub fn current(&self) -> u64 {
        *self.keys.keys().next_back().unwrap_or(&0)
    }

    pub fn get(&self, epoch: u64) -> Option<[u8; KEY_LEN]> {
        self.keys.get(&epoch).copied()
    }

    pub fn insert(&mut self, epoch: u64, key: [u8; KEY_LEN]) {
        if epoch == 0 {
            return;
        }
        self.keys.insert(epoch, key);
        self.prune();
    }

    pub fn remove(&mut self, epoch: u64) -> bool {
        epoch != 0 && self.keys.remove(&epoch).is_some()
    }

    /// Content keys (epochs ≥ 1), for storing.
    pub fn content(&self) -> BTreeMap<u64, [u8; KEY_LEN]> {
        self.keys.iter().filter(|(e, _)| **e != 0).map(|(e, k)| (*e, *k)).collect()
    }

    pub fn handshake(&self) -> [u8; KEY_LEN] {
        self.keys[&0]
    }

    /// Frame = epoch (8 bytes, big endian) ‖ nonce (24) ‖ ciphertext.
    pub fn seal(&self, epoch: u64, plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        let key = self.keys.get(&epoch).ok_or_else(|| anyhow::anyhow!("no key for epoch {epoch}"))?;
        let nonce: [u8; NONCE_LEN] = random();
        let ct = XChaCha20Poly1305::new(key.into())
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: &aad(&self.share_id, epoch) })
            .map_err(|_| anyhow::anyhow!("encryption failed"))?;
        let mut out = Vec::with_capacity(8 + NONCE_LEN + ct.len());
        out.extend_from_slice(&epoch.to_be_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Open a frame; returns its epoch and plaintext.
    pub fn open(&self, frame: &[u8]) -> anyhow::Result<(u64, Vec<u8>)> {
        if frame.len() < 8 + NONCE_LEN + 16 {
            anyhow::bail!("frame too short");
        }
        let epoch = u64::from_be_bytes(frame[..8].try_into().expect("8 bytes"));
        let key = self.keys.get(&epoch).ok_or_else(|| anyhow::anyhow!("frame sealed with an unknown key (epoch {epoch})"))?;
        let (nonce, ct) = frame[8..].split_at(NONCE_LEN);
        let plain = XChaCha20Poly1305::new(key.into())
            .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad: &aad(&self.share_id, epoch) })
            .map_err(|_| anyhow::anyhow!("frame failed authentication (wrong project key?)"))?;
        Ok((epoch, plain))
    }
}

/// A key only the two endpoints of this TLS session know (TLS 1.3 exporter), for handing over
/// secrets such as a new content key.
pub fn session_key(conn: &iroh::endpoint::Connection, share_id: &[u8]) -> anyhow::Result<[u8; KEY_LEN]> {
    let mut out = [0u8; KEY_LEN];
    conn.export_keying_material(&mut out, b"velltex-collab secret handover v1", share_id)
        .map_err(|e| anyhow::anyhow!("could not derive a session key: {e:?}"))?;
    Ok(out)
}

/// Seal a small secret under a one-off key (see [`session_key`]).
pub fn seal_secret(key: &[u8; KEY_LEN], label: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce: [u8; NONCE_LEN] = random();
    let ct = XChaCha20Poly1305::new(key.into())
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: label })
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    out
}

pub fn open_secret(key: &[u8; KEY_LEN], label: &[u8], sealed: &[u8]) -> anyhow::Result<Vec<u8>> {
    if sealed.len() < NONCE_LEN + 16 {
        anyhow::bail!("sealed secret too short");
    }
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    XChaCha20Poly1305::new(key.into())
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad: label })
        .map_err(|_| anyhow::anyhow!("sealed secret failed authentication"))
}

/// Constant-time comparison for secrets.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_name_their_epoch() {
        let mut content = BTreeMap::new();
        content.insert(1, random::<32>());
        let mut k = Keys::new(b"share-a", random(), &content);
        assert_eq!(k.current(), 1);
        let f0 = k.seal(0, b"hello").unwrap();
        let f1 = k.seal(1, b"content").unwrap();
        assert_eq!(k.open(&f0).unwrap(), (0, b"hello".to_vec()));
        assert_eq!(k.open(&f1).unwrap(), (1, b"content".to_vec()));
        // Another project (share id = associated data) or a tampered frame: rejected.
        let other = Keys::new(b"share-b", k.handshake(), &k.content());
        assert!(other.open(&f1).is_err());
        let mut bad = f1.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(k.open(&bad).is_err());
        // Changing the epoch header makes the frame fail authentication.
        k.insert(2, random());
        let mut moved = f1.clone();
        moved[7] = 2;
        assert!(k.open(&moved).is_err());
        // Someone with only the handshake key cannot read content.
        let outsider = Keys::new(b"share-a", k.handshake(), &BTreeMap::new());
        assert!(outsider.open(&f1).is_err());
        assert_eq!(outsider.current(), 0);
        // Old content keys are pruned, the handshake key never.
        for e in 3..20 {
            k.insert(e, random());
        }
        // Epoch 0 is the immutable handshake key and cannot be overwritten or removed.
        let hs = k.handshake();
        k.insert(0, random());
        assert_eq!(k.handshake(), hs);
        assert!(!k.remove(0));
        assert!(k.remove(19));
        assert!(k.get(19).is_none());
    }

    #[test]
    fn secrets_roundtrip() {
        let key = random::<32>();
        let s = seal_secret(&key, b"label", b"secret");
        assert_eq!(open_secret(&key, b"label", &s).unwrap(), b"secret");
        assert!(open_secret(&key, b"other", &s).is_err());
        assert!(open_secret(&random::<32>(), b"label", &s).is_err());
    }

    #[test]
    fn provider_prefers_the_hybrid_pq_group() {
        let p = pq_crypto_provider();
        let names: Vec<String> = p.kx_groups.iter().map(|g| format!("{:?}", g.name())).collect();
        assert_eq!(names, ["X25519MLKEM768", "X25519"]);
    }
}
