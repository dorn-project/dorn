//! Shared package identities, targets, and digests. This crate does not resolve dependencies or access storage.

use std::{
    collections::BTreeMap,
    fmt,
    io::{self, Read, Write},
    path::PathBuf,
    str::FromStr,
};

pub use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid package name: {0}")]
    PackageName(String),
    #[error("invalid BLAKE3 digest: {0}")]
    Digest(String),
    #[error("invalid target triple: {0}")]
    Target(String),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PackageName(String);

impl TryFrom<String> for PackageName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        if name.len() <= 64
            && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            Ok(Self(name))
        } else {
            Err(Error::PackageName(name))
        }
    }
}

impl From<PackageName> for String {
    fn from(name: PackageName) -> Self {
        name.0
    }
}

impl FromStr for PackageName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        name.to_owned().try_into()
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceId {
    Registry { name: String },
    Git { url: String, rev: String },
    Path(PathBuf),
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PackageId {
    pub name: PackageName,
    pub version: Version,
    pub source: SourceId,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest([u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// Copy bytes while computing the digest of the copied content.
    pub fn copy(mut reader: impl Read, mut writer: impl Write) -> io::Result<Self> {
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(Self(*hasher.finalize().as_bytes())),
                Ok(n) => {
                    writer.write_all(&buffer[..n])?;
                    hasher.update(&buffer[..n]);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }

    pub fn hex(&self) -> String {
        use fmt::Write as _;
        let mut hex = String::with_capacity(64);
        for byte in self.0 {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }
}

impl FromStr for Digest {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        let invalid = || Error::Digest(value.to_owned());
        let hex = value.strip_prefix("blake3:").ok_or_else(invalid)?;
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut digest = [0; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        Ok(Self(digest))
    }
}

impl TryFrom<String> for Digest {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        value.parse()
    }
}

impl From<Digest> for String {
    fn from(value: Digest) -> Self {
        value.to_string()
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "blake3:{}", self.hex())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Arch {
    X86_64,
    Aarch64,
    Other(String),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Os {
    Linux,
    Windows,
    Macos,
    Other(String),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Env {
    Gnu,
    Musl,
    Msvc,
    Mingw,
    None,
    Other(String),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Target {
    pub arch: Arch,
    pub os: Os,
    pub env: Env,
}

impl Target {
    pub fn host() -> Self {
        let os = Self::os(std::env::consts::OS);
        let env = if cfg!(all(target_os = "windows", target_env = "gnu")) {
            Env::Mingw
        } else if cfg!(target_env = "gnu") {
            Env::Gnu
        } else if cfg!(target_env = "musl") {
            Env::Musl
        } else if cfg!(target_env = "msvc") {
            Env::Msvc
        } else if cfg!(target_env = "") {
            Env::None
        } else {
            Env::Other("unknown".into())
        };
        Self {
            arch: Self::arch(std::env::consts::ARCH),
            os,
            env,
        }
    }

    fn arch(value: &str) -> Arch {
        match value {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            other => Arch::Other(other.into()),
        }
    }

    fn os(value: &str) -> Os {
        match value {
            "linux" => Os::Linux,
            "windows" => Os::Windows,
            "macos" => Os::Macos,
            other => Os::Other(other.into()),
        }
    }

    fn env(value: &str) -> Env {
        match value {
            "gnu" => Env::Gnu,
            "musl" => Env::Musl,
            "msvc" => Env::Msvc,
            "mingw" => Env::Mingw,
            other => Env::Other(other.into()),
        }
    }
}

impl FromStr for Target {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        let invalid = || Error::Target(value.to_owned());
        let mut parts = value.split('-');
        let arch = parts.next().ok_or_else(invalid)?;
        let os = parts.next().ok_or_else(invalid)?;
        let env = parts.next();
        let valid = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if parts.next().is_some()
            || !valid(arch)
            || !valid(os)
            || env.is_some_and(|part| !valid(part))
        {
            return Err(invalid());
        }
        Ok(Self {
            arch: Self::arch(arch),
            os: Self::os(os),
            env: env.map_or(Env::None, Self::env),
        })
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let arch = match &self.arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
            Arch::Other(value) => value,
        };
        let os = match &self.os {
            Os::Linux => "linux",
            Os::Windows => "windows",
            Os::Macos => "macos",
            Os::Other(value) => value,
        };
        let env = match &self.env {
            Env::Gnu => "gnu",
            Env::Musl => "musl",
            Env::Msvc => "msvc",
            Env::Mingw => "mingw",
            Env::None => return write!(f, "{arch}-{os}"),
            Env::Other(value) => value,
        };
        write!(f, "{arch}-{os}-{env}")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencySpec {
    pub name: PackageName,
    pub req: VersionReq,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageSummary {
    pub id: PackageId,
    pub checksum: Digest,
    pub dependencies: Vec<DependencySpec>,
    pub features: BTreeMap<String, Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_names() {
        assert_eq!("a-0_b".parse::<PackageName>().unwrap().to_string(), "a-0_b");
        assert!("a".repeat(64).parse::<PackageName>().is_ok());
        assert!("a".repeat(65).parse::<PackageName>().is_err());
        for invalid in ["", "A", "é", "_name", "0name", "a/b"] {
            assert!(invalid.parse::<PackageName>().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn digest_round_trips() {
        let empty = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";
        assert_eq!(Digest::of(b"").to_string(), empty);
        assert_eq!(empty.parse::<Digest>().unwrap(), Digest::of(b""));
        assert!("".parse::<Digest>().is_err());
        assert!(
            format!("blake3:+{}", "0".repeat(63))
                .parse::<Digest>()
                .is_err()
        );
    }

    #[test]
    fn target_round_trips() {
        for triple in [
            "x86_64-windows-msvc",
            "aarch64-macos",
            "aarch64-linux-musl",
            "riscv64-solaris-other",
        ] {
            assert_eq!(triple.parse::<Target>().unwrap().to_string(), triple);
        }
        assert_eq!(
            Target::host().to_string().parse::<Target>().unwrap(),
            Target::host()
        );
        for invalid in [
            "",
            "aarch64",
            "x86_64-linux-",
            "x86_64--gnu",
            "x86_64-linux-gnu-extra",
        ] {
            assert!(invalid.parse::<Target>().is_err(), "{invalid:?}");
        }
    }
}
