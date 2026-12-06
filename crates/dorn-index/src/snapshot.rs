use std::{collections::BTreeMap, fmt, str::FromStr};

use dorn_core::{Digest, PackageName};
use serde::{Deserialize, Serialize};

use crate::{
    Error, PackageIndex, encode, lowercase_hex, parse, validate_version, verify_blob, web_url,
};

pub const MANIFEST_PATH: &str = index_path!("/manifest.json");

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
    pub packages: BTreeMap<PackageName, Digest>,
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
        if !web_url(&self.registry, true) {
            return Err(Error::Invalid("registry identity"));
        }
        Ok(())
    }

    /// Verify a package shard against this manifest.
    pub fn verify_package(&self, name: &PackageName, bytes: &[u8]) -> Result<PackageIndex, Error> {
        let digest = self.packages.get(name).ok_or(Error::PackageMismatch)?;
        verify_blob(bytes, digest)?;
        let index = PackageIndex::parse(bytes)?;
        if &index.name != name {
            return Err(Error::PackageMismatch);
        }
        Ok(index)
    }
}
