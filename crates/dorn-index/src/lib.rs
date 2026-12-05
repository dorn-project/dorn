//! Native Git registry v1 wire formats. No network, Git, archive, or lockfile I/O.

macro_rules! index_path {
    ($suffix:literal) => {
        concat!("git-index/v1", $suffix)
    };
}

mod package;
mod snapshot;

pub use package::{
    Backend, Build, ConversionStatus, Dependency, Metadata, PackageIndex, Provenance, Release,
    SourcePin, package_index_path, release_dir,
};
pub use snapshot::{Checkpoint, GitOid, MANIFEST_PATH, Manifest, SIGNATURES_PATH, Signatures};

use dorn_core::Digest;
use serde::{Serialize, de::DeserializeOwned};

pub const FORMAT_VERSION: u32 = 1;
pub const INDEX_PATH: &str = index_path!("");
pub const PACKAGE_INDEX_DIR: &str = index_path!("/packages");

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid registry JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported Git registry schema {0}")]
    UnsupportedVersion(u32),
    #[error("registry document is not canonical JSON")]
    NonCanonical,
    #[error("invalid registry metadata: {0}")]
    Invalid(&'static str),
    #[error("registry blob digest mismatch")]
    DigestMismatch,
    #[error("package is not in the registry manifest or has the wrong identity")]
    PackageMismatch,
    #[error("invalid pinned Ed25519 public key or no keys configured")]
    TrustRoot,
    #[error("no valid signature from a pinned registry key")]
    Signature,
    #[error("registry identity does not match configuration")]
    RegistryIdentity,
    #[error("registry manifest is not yet valid or has expired")]
    Freshness,
    #[error("registry manifest violates the trusted sequence or checkpoint")]
    Rollback,
    #[error("invalid recipe: {0}")]
    Recipe(#[from] dorn_recipe::Error),
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut value = serde_json::to_value(value)?;
    value.sort_all_objects();
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn parse<T: Serialize + DeserializeOwned>(
    bytes: &[u8],
    validate: impl FnOnce(&T) -> Result<(), Error>,
) -> Result<T, Error> {
    let value = serde_json::from_slice(bytes)?;
    validate(&value)?;
    if encode(&value)? != bytes {
        return Err(Error::NonCanonical);
    }
    Ok(value)
}

fn validate_version(schema: u32) -> Result<(), Error> {
    if schema == FORMAT_VERSION {
        Ok(())
    } else {
        Err(Error::UnsupportedVersion(schema))
    }
}

fn lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn strictly_sorted<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}

fn web_url(value: &str, https_only: bool) -> bool {
    let authority = value
        .strip_prefix("https://")
        .or_else(|| {
            (!https_only)
                .then(|| value.strip_prefix("http://"))
                .flatten()
        })
        .and_then(|rest| rest.split(['/', '?', '#']).next());
    authority.is_some_and(|part| !part.is_empty() && !part.contains('@'))
        && !value
            .chars()
            .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
        && url::Url::parse(value).is_ok_and(|url| {
            (url.scheme() == "https" || (!https_only && url.scheme() == "http"))
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && (!https_only || url.fragment().is_none())
        })
}

/// Verify raw Git blob bytes (not the Git object header or worktree representation).
pub fn verify_blob(bytes: &[u8], expected: &Digest) -> Result<(), Error> {
    if &Digest::of(bytes) == expected {
        Ok(())
    } else {
        Err(Error::DigestMismatch)
    }
}
