//! Sealed envelope for secrets typed on one device and opened on the chat's host.
//!
//! The host makes an ephemeral X25519 key per request and publishes its public half. A client
//! makes its own ephemeral key, agrees on a shared secret, derives a ChaCha20-Poly1305 key with
//! HKDF-SHA256 (salt = request id) and seals the JSON of the values, binding `chatId || requestId`
//! as AAD. Only the host's private key (consumed by [`open`]) can open it.

use std::collections::BTreeMap;
use std::fmt;

use base64::{Engine, engine::general_purpose::STANDARD};
use commutator_proto::SealedSecret;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{EphemeralPrivateKey, UnparsedPublicKey, X25519, agree_ephemeral};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::{SecureRandom, SystemRandom};

const INFO: &[u8] = b"commutator secret v1";

/// Errors never carry inputs, keys or plaintext.
#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("bad key")]
    Key,
    #[error("could not seal")]
    Seal,
    #[error("could not open")]
    Open,
}

/// The host's half of one request: an ephemeral private key, used once.
pub struct HostKey {
    private: EphemeralPrivateKey,
    public: String,
}

impl fmt::Debug for HostKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostKey(..)")
    }
}

impl HostKey {
    pub fn new() -> Result<Self, SealError> {
        let private = EphemeralPrivateKey::generate(&X25519, &SystemRandom::new())
            .map_err(|_| SealError::Key)?;
        let public = private.compute_public_key().map_err(|_| SealError::Key)?;
        Ok(Self {
            public: STANDARD.encode(public.as_ref()),
            private,
        })
    }

    /// The public key, base64.
    pub fn public(&self) -> &str {
        &self.public
    }
}

fn aead_key(shared: &[u8], request_id: &str) -> Result<LessSafeKey, SealError> {
    let prk = Salt::new(HKDF_SHA256, request_id.as_bytes()).extract(shared);
    let okm = prk
        .expand(&[INFO], &CHACHA20_POLY1305)
        .map_err(|_| SealError::Key)?;
    let key = UnboundKey::from(okm);
    Ok(LessSafeKey::new(key))
}

fn aad(chat_id: &str, request_id: &str) -> Vec<u8> {
    [chat_id.as_bytes(), request_id.as_bytes()].concat()
}

/// Seal `values` to the host's public key for this chat and request.
pub fn seal(
    host_public: &str,
    chat_id: &str,
    request_id: &str,
    values: &BTreeMap<String, String>,
) -> Result<SealedSecret, SealError> {
    let host_public = STANDARD.decode(host_public).map_err(|_| SealError::Key)?;
    let rng = SystemRandom::new();
    let mine = EphemeralPrivateKey::generate(&X25519, &rng).map_err(|_| SealError::Key)?;
    let client_key = mine.compute_public_key().map_err(|_| SealError::Key)?;
    let key = agree_ephemeral(
        mine,
        &UnparsedPublicKey::new(&X25519, host_public),
        |shared| aead_key(shared, request_id),
    )
    .map_err(|_| SealError::Key)??;

    let mut nonce = [0u8; 12];
    rng.fill(&mut nonce).map_err(|_| SealError::Seal)?;
    let mut buf = serde_json::to_vec(values).map_err(|_| SealError::Seal)?;
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad(chat_id, request_id)),
        &mut buf,
    )
    .map_err(|_| SealError::Seal)?;
    Ok(SealedSecret {
        client_key: STANDARD.encode(client_key.as_ref()),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(buf),
    })
}

/// Open an envelope with the host's key, which is consumed.
pub fn open(
    key: HostKey,
    chat_id: &str,
    request_id: &str,
    sealed: &SealedSecret,
) -> Result<BTreeMap<String, String>, SealError> {
    let client_key = STANDARD
        .decode(&sealed.client_key)
        .map_err(|_| SealError::Open)?;
    let nonce = STANDARD
        .decode(&sealed.nonce)
        .map_err(|_| SealError::Open)?;
    let mut buf = STANDARD
        .decode(&sealed.ciphertext)
        .map_err(|_| SealError::Open)?;
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| SealError::Open)?;
    let aead = agree_ephemeral(
        key.private,
        &UnparsedPublicKey::new(&X25519, client_key),
        |shared| aead_key(shared, request_id),
    )
    .map_err(|_| SealError::Open)?
    .map_err(|_| SealError::Open)?;
    let plain = aead
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad(chat_id, request_id)),
            &mut buf,
        )
        .map_err(|_| SealError::Open)?;
    serde_json::from_slice(plain).map_err(|_| SealError::Open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> BTreeMap<String, String> {
        BTreeMap::from([("value".to_string(), "hunter2".to_string())])
    }

    #[test]
    fn round_trip() {
        let key = HostKey::new().unwrap();
        let sealed = seal(key.public(), "c", "r", &values()).unwrap();
        assert_eq!(open(key, "c", "r", &sealed).unwrap(), values());
    }

    #[test]
    fn another_chat_or_request_cannot_open() {
        for (c, r) in [("c2", "r"), ("c", "r2")] {
            let key = HostKey::new().unwrap();
            let sealed = seal(key.public(), "c", "r", &values()).unwrap();
            assert!(matches!(open(key, c, r, &sealed), Err(SealError::Open)));
        }
    }

    #[test]
    fn tampered_ciphertext_fails() {
        let key = HostKey::new().unwrap();
        let mut sealed = seal(key.public(), "c", "r", &values()).unwrap();
        let mut raw = STANDARD.decode(&sealed.ciphertext).unwrap();
        raw[0] ^= 1;
        sealed.ciphertext = STANDARD.encode(raw);
        assert!(matches!(open(key, "c", "r", &sealed), Err(SealError::Open)));
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        let key = HostKey::new().unwrap();
        let sealed = SealedSecret {
            client_key: "x".into(),
            nonce: "".into(),
            ciphertext: "!!".into(),
        };
        assert!(open(key, "c", "r", &sealed).is_err());
    }

    #[test]
    fn sealed_json_never_holds_the_value() {
        let key = HostKey::new().unwrap();
        let sealed = seal(key.public(), "c", "r", &values()).unwrap();
        assert!(!serde_json::to_string(&sealed).unwrap().contains("hunter2"));
    }

    #[test]
    fn debug_hides_the_key() {
        let key = HostKey::new().unwrap();
        assert_eq!(format!("{key:?}"), "HostKey(..)");
    }
}
