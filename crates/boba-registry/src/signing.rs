use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};

use crate::Error;

pub(super) fn keys(pins: &[String]) -> Result<Vec<VerifyingKey>, Error> {
    pins.iter()
        .map(|pin| {
            let key = pin
                .strip_prefix("ed25519:")
                .and_then(|encoded| STANDARD.decode(encoded).ok())
                .and_then(|bytes| bytes.try_into().ok())
                .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
                .filter(|key| !key.is_weak());
            key.ok_or_else(|| Error::Signature("invalid Ed25519 public key".into()))
        })
        .collect()
}

pub(super) fn verify(
    keys: &[VerifyingKey],
    path: &str,
    bytes: &[u8],
    signature: Option<&[u8]>,
) -> Result<(), Error> {
    let signature = signature
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| STANDARD.decode(text.trim()).ok())
        .and_then(|bytes| Signature::from_slice(&bytes).ok());
    if signature.is_some_and(|signature| {
        keys.iter()
            .any(|key| key.verify_strict(bytes, &signature).is_ok())
    }) {
        Ok(())
    } else {
        Err(Error::Signature(format!(
            "missing or invalid signature for {path}"
        )))
    }
}
