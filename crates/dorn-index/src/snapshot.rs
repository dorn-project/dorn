use std::{collections::BTreeMap, fmt, str::FromStr};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use dorn_core::{Digest, PackageName};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{
    Error, PackageIndex, encode, lowercase_hex, parse, strictly_sorted, validate_version,
    verify_blob, web_url,
};

pub const MANIFEST_PATH: &str = index_path!("/manifest.json");
pub const SIGNATURES_PATH: &str = index_path!("/manifest.sig.json");
const DOMAIN: &[u8] = b"dorn-git-registry-v1 manifest\0";
const MAX_INTEGER: u64 = (1 << 53) - 1;
const MAX_VALIDITY_SECONDS: u64 = 30 * 24 * 60 * 60;

/// A full, lowercase SHA-256 Git commit OID (without an algorithm prefix).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct GitOid(String);

impl TryFrom<String> for GitOid {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        if lowercase_hex(&value, 64) && value.bytes().any(|b| b != b'0') {
            Ok(Self(value))
        } else {
            Err(Error::Invalid("SHA-256 Git commit OID"))
        }
    }
}

impl From<GitOid> for String {
    fn from(value: GitOid) -> Self {
        value.0
    }
}

impl FromStr for GitOid {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        value.to_owned().try_into()
    }
}

impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub registry: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub packages: BTreeMap<PackageName, Digest>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Signatures {
    pub schema: u32,
    pub signatures: Vec<String>,
}

/// Persist the last accepted head per configured registry identity and update ref.
/// Only the signed sequence and manifest digest identify the trusted checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    /// The observed Git commit, recorded for retrieval but not authenticated.
    pub revision: GitOid,
    pub sequence: u64,
    pub manifest: Digest,
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        parse(bytes, Self::validate)
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        encode(self)
    }

    pub fn digest(&self) -> Result<Digest, Error> {
        Ok(Digest::of(&self.canonical_bytes()?))
    }

    pub fn validate(&self) -> Result<(), Error> {
        validate_version(self.schema)?;
        if !web_url(&self.registry, true)
            || !(1..=MAX_INTEGER).contains(&self.sequence)
            || self.expires_at > MAX_INTEGER
            || !(1..=MAX_VALIDITY_SECONDS).contains(&self.expires_at.saturating_sub(self.issued_at))
        {
            return Err(Error::Invalid(
                "registry identity, sequence or validity interval",
            ));
        }
        Ok(())
    }

    /// Authenticate a package shard against this manifest. Authenticate the manifest first.
    pub fn verify_package(&self, name: &PackageName, bytes: &[u8]) -> Result<PackageIndex, Error> {
        let digest = self.packages.get(name).ok_or(Error::PackageMismatch)?;
        verify_blob(bytes, digest)?;
        let index = PackageIndex::parse(bytes)?;
        if &index.name != name {
            return Err(Error::PackageMismatch);
        }
        Ok(index)
    }

    /// Check freshness and rollback after verifying the manifest signature and identity.
    /// A higher sequence advances the checkpoint; an equal sequence requires the
    /// same manifest digest. The returned revision is observational, not a trust input.
    pub fn check_head(
        &self,
        revision: &GitOid,
        now: u64,
        minimum_sequence: u64,
        previous: Option<&Checkpoint>,
    ) -> Result<Checkpoint, Error> {
        let manifest = self.digest()?;
        if !(self.issued_at..self.expires_at).contains(&now) {
            return Err(Error::Freshness);
        }
        let next = Checkpoint {
            revision: revision.clone(),
            sequence: self.sequence,
            manifest,
        };
        if self.sequence < minimum_sequence
            || previous.is_some_and(|old| {
                next.sequence < old.sequence
                    || (next.sequence == old.sequence && next.manifest != old.manifest)
            })
        {
            return Err(Error::Rollback);
        }
        Ok(next)
    }

    fn signing_message(&self) -> Result<Vec<u8>, Error> {
        let mut message = DOMAIN.to_vec();
        message.extend(self.canonical_bytes()?);
        Ok(message)
    }
}

fn decode<const N: usize>(encoded: &str) -> Option<[u8; N]> {
    let bytes = STANDARD.decode(encoded).ok()?.try_into().ok()?;
    (STANDARD.encode(bytes) == encoded).then_some(bytes)
}

impl Signatures {
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        parse(bytes, Self::validate)
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        encode(self)
    }

    pub fn validate(&self) -> Result<(), Error> {
        validate_version(self.schema)?;
        if self.signatures.is_empty()
            || !strictly_sorted(&self.signatures)
            || self
                .signatures
                .iter()
                .any(|sig| decode::<64>(sig).is_none())
        {
            return Err(Error::Invalid("Ed25519 signature encoding, order or count"));
        }
        Ok(())
    }

    /// Sign the canonical manifest bytes using raw 32-byte Ed25519 seeds.
    pub fn sign(manifest: &Manifest, seeds: &[[u8; 32]]) -> Result<Self, Error> {
        let message = manifest.signing_message()?;
        let mut signatures: Vec<_> = seeds
            .iter()
            .map(|seed| STANDARD.encode(SigningKey::from_bytes(seed).sign(&message).to_bytes()))
            .collect();
        signatures.sort();
        signatures.dedup();
        let result = Self {
            schema: crate::FORMAT_VERSION,
            signatures,
        };
        result.validate()?;
        Ok(result)
    }

    /// Require an out-of-band pinned signature and exact configured registry identity.
    /// Does not check time, sequence, or Git history (for historical lock replay).
    pub fn verify(
        &self,
        manifest: &Manifest,
        registry: &str,
        trusted_keys: &[String],
    ) -> Result<(), Error> {
        self.validate()?;
        if manifest.registry != registry {
            return Err(Error::RegistryIdentity);
        }
        let message = manifest.signing_message()?;
        let keys: Vec<_> = trusted_keys
            .iter()
            .map(|pin| {
                pin.strip_prefix("ed25519:")
                    .and_then(decode::<32>)
                    .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
                    .filter(|key| !key.is_weak())
                    .ok_or(Error::TrustRoot)
            })
            .collect::<Result<_, _>>()?;
        if keys.is_empty() {
            return Err(Error::TrustRoot);
        }
        for encoded in &self.signatures {
            let sig = Signature::from_bytes(&decode::<64>(encoded).ok_or(Error::Signature)?);
            if keys
                .iter()
                .any(|key| key.verify_strict(&message, &sig).is_ok())
            {
                return Ok(());
            }
        }
        Err(Error::Signature)
    }
}
