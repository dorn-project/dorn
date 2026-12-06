//! Shared package identities, targets, and digests. This crate does not resolve dependencies or access storage.

use std::{
    collections::BTreeMap,
    fmt,
    io::{self, Read, Write},
    str::FromStr,
};

pub use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

pub mod cfg;

pub const MAX_EXPANDED_SOURCE_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid package name: {0}")]
    PackageName(String),
    #[error("invalid BLAKE3 digest: {0}")]
    Digest(String),
    #[error("invalid target triple: {0}")]
    Target(String),
    #[error("invalid source ID: {0}")]
    SourceId(String),
    #[error("invalid registry protocol: {0}")]
    RegistryProtocol(String),
    #[error("invalid cfg expression at byte {offset}: {message}")]
    Cfg {
        offset: usize,
        message: &'static str,
    },
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PackageName(String);

impl PackageName {
    pub fn namespace(&self) -> Option<&str> {
        self.0.rsplit_once('/').map(|(namespace, _)| namespace)
    }

    pub fn leaf(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, leaf)| leaf)
    }
}

fn lower_ident(value: &str) -> bool {
    value.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

impl TryFrom<String> for PackageName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        if name.split('/').count() <= 4
            && name.split('/').all(|segment| {
                segment.len() <= 64
                    && lower_ident(segment)
                    && !matches!(segment, "con" | "prn" | "aux" | "nul")
                    && !matches!(
                        segment.as_bytes(),
                        [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
                    )
            })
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

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RegistryProtocol {
    Dorn,
    Conan,
    Vcpkg,
    Other(String),
}

impl FromStr for RegistryProtocol {
    type Err = Error;

    fn from_str(protocol: &str) -> Result<Self, Error> {
        match protocol {
            "dorn" => Ok(Self::Dorn),
            "conan" => Ok(Self::Conan),
            "vcpkg" => Ok(Self::Vcpkg),
            other if lower_ident(other) => Ok(Self::Other(other.into())),
            _ => Err(Error::RegistryProtocol(protocol.into())),
        }
    }
}

impl fmt::Display for RegistryProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Dorn => "dorn",
            Self::Conan => "conan",
            Self::Vcpkg => "vcpkg",
            Self::Other(protocol) => protocol,
        })
    }
}

/// Placeholder until a public Dorn index exists; `.invalid` is reserved by RFC 2606.
pub const DEFAULT_REGISTRY_URL: &str = "https://index.dorn.invalid/";

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum SourceId {
    Registry {
        protocol: RegistryProtocol,
        url: String,
    },
    Git {
        url: String,
        rev: String,
    },
    Path(String),
}

impl SourceId {
    pub fn default_registry() -> Self {
        Self::Registry {
            protocol: RegistryProtocol::Dorn,
            url: DEFAULT_REGISTRY_URL.into(),
        }
    }

    /// A host-independent, slash-separated path relative to the project.
    pub fn path(path: &str) -> Result<Self, Error> {
        if path == "." {
            return Ok(Self::Path(path.into()));
        }
        if path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
            || path
                .split('/')
                .any(|segment| matches!(segment, "" | "." | ".."))
        {
            return Err(Error::SourceId(format!("path+{path}")));
        }
        Ok(Self::Path(path.into()))
    }
}

impl FromStr for SourceId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        let valid = |part: &str| {
            !part.is_empty() && !part.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        };
        if let Some(path) = value.strip_prefix("path+") {
            return Self::path(path);
        }
        if let Some((protocol, url)) = value
            .strip_prefix("registry+")
            .and_then(|rest| rest.split_once('+'))
        {
            if valid(url) {
                return Ok(Self::Registry {
                    protocol: protocol.parse()?,
                    url: url.into(),
                });
            }
        }
        if let Some((url, rev)) = value
            .strip_prefix("git+")
            .and_then(|rest| rest.rsplit_once('#'))
        {
            if valid(url) && valid(rev) {
                return Ok(Self::Git {
                    url: url.into(),
                    rev: rev.into(),
                });
            }
        }
        Err(Error::SourceId(value.into()))
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registry { protocol, url } => write!(f, "registry+{protocol}+{url}"),
            Self::Git { url, rev } => write!(f, "git+{url}#{rev}"),
            Self::Path(path) => write!(f, "path+{path}"),
        }
    }
}

impl TryFrom<String> for SourceId {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        value.parse()
    }
}

impl From<SourceId> for String {
    fn from(source: SourceId) -> Self {
        source.to_string()
    }
}

/// A name is unique within a source, not across sources.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PackageKey {
    pub source: SourceId,
    pub name: PackageName,
}

/// A versioned identity is the tuple (source, name, version).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct PackageId {
    pub name: PackageName,
    pub version: Version,
    pub source: SourceId,
}

impl PackageId {
    pub fn key(&self) -> PackageKey {
        PackageKey {
            source: self.source.clone(),
            name: self.name.clone(),
        }
    }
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
        let mut buffer = [0; 16 * 1024];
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

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Target {
    pub arch: Arch,
    pub os: Os,
    pub env: Env,
}

impl Target {
    pub const TIER1: [Self; 6] = [
        Self {
            arch: Arch::X86_64,
            os: Os::Linux,
            env: Env::Gnu,
        },
        Self {
            arch: Arch::X86_64,
            os: Os::Windows,
            env: Env::Msvc,
        },
        Self {
            arch: Arch::X86_64,
            os: Os::Macos,
            env: Env::None,
        },
        Self {
            arch: Arch::Aarch64,
            os: Os::Linux,
            env: Env::Gnu,
        },
        Self {
            arch: Arch::Aarch64,
            os: Os::Windows,
            env: Env::Msvc,
        },
        Self {
            arch: Arch::Aarch64,
            os: Os::Macos,
            env: Env::None,
        },
    ];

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

impl TryFrom<String> for Target {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Error> {
        value.parse()
    }
}

impl From<Target> for String {
    fn from(target: Target) -> Self {
        target.to_string()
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
    pub source: SourceId,
    pub cfg: Option<cfg::CfgExpr>,
    pub req: VersionReq,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageSummary {
    pub id: PackageId,
    pub checksum: Digest,
    pub sha256: Option<String>,
    pub download_url: Option<String>,
    pub dependencies: Vec<DependencySpec>,
    pub features: BTreeMap<String, Vec<String>>,
    pub build: PackageBuild,
    pub language: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackageBuild {
    pub backend: String,
    pub options: BTreeMap<String, String>,
}

impl Default for PackageBuild {
    fn default() -> Self {
        Self {
            backend: "cmake".into(),
            options: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_names() {
        assert_eq!("a-0_b".parse::<PackageName>().unwrap().to_string(), "a-0_b");
        let flat: PackageName = "zlib".parse().unwrap();
        assert_eq!(flat.namespace(), None);
        assert_eq!(flat.leaf(), "zlib");
        let scoped: PackageName = "vendor/team/graphics/lib-2".parse().unwrap();
        assert_eq!(scoped.namespace(), Some("vendor/team/graphics"));
        assert_eq!(scoped.leaf(), "lib-2");
        assert!("a".repeat(64).parse::<PackageName>().is_ok());
        assert!("a".repeat(65).parse::<PackageName>().is_err());
        assert!(
            format!("vendor/{}", "a".repeat(65))
                .parse::<PackageName>()
                .is_err()
        );
        for invalid in [
            "",
            "A",
            "é",
            "_name",
            "0name",
            "/a",
            "a/",
            "a//b",
            "a/0b",
            "a/b/c/d/e",
            "con",
            "a/prn",
            "aux/a",
            "a/nul/b",
            "com1/a",
            "a/lpt9",
        ] {
            assert!(invalid.parse::<PackageName>().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn source_text_round_trips() {
        for source in [
            "registry+dorn+https://index.dorn.invalid/",
            "registry+conan+https://packages.example.org/",
            "registry+vcpkg+https://registry.example.org/",
            "registry+custom_v2+https://registry.example.org/+index",
            "git+https://example.org/repo#fragment#revision",
            "path+vendor/package with spaces",
            "path+.",
        ] {
            assert_eq!(source.parse::<SourceId>().unwrap().to_string(), source);
        }
        assert_eq!(
            SourceId::default_registry().to_string(),
            format!("registry+dorn+{DEFAULT_REGISTRY_URL}")
        );
        for invalid in [
            "",
            "registry+dorn+",
            "registry+Invalid+url",
            "git+#rev",
            "git+url#",
            "path+",
            "path+C:/x",
            "path+a\\b",
            "path+/abs",
            "path+a//b",
            "path+../escape",
            "path+a/./b",
            "path+a/",
        ] {
            assert!(invalid.parse::<SourceId>().is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn package_key_ignores_version_but_distinguishes_sources() {
        let mut package = PackageId {
            name: "vendor/zlib".parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::default_registry(),
        };
        let key = package.key();
        package.version = Version::new(2, 0, 0);
        assert_eq!(package.key(), key);
        package.source = SourceId::path("vendor/zlib").unwrap();
        assert_ne!(package.key(), key);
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

    #[test]
    fn tier_one_targets_cover_the_six_platforms() {
        assert_eq!(
            Target::TIER1.map(|target| target.to_string()),
            [
                "x86_64-linux-gnu",
                "x86_64-windows-msvc",
                "x86_64-macos",
                "aarch64-linux-gnu",
                "aarch64-windows-msvc",
                "aarch64-macos",
            ]
        );
    }
}
