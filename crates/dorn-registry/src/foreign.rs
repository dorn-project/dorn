//! Foreign version ordering helpers and the static Conan/vcpkg registry adapter.

mod adapter;

pub use adapter::{ForeignIndex, ForeignPin, ForeignRegistry, ForeignRelease, ReadFile};

use dorn_core::{SourceId, Version};

use crate::Error;

/// For vcpkg ports using the `version-semver` scheme only.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct VcpkgSemver {
    pub upstream: Version,
    pub port_revision: u32,
}

impl std::str::FromStr for VcpkgSemver {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let invalid = || Error::Index(format!("invalid vcpkg semantic version {text:?}"));
        let (upstream, port_revision) = match text.split_once('#') {
            Some((version, port))
                if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                (version, port.parse().map_err(|_| invalid())?)
            }
            Some(_) => return Err(invalid()),
            None => (text, 0),
        };
        let mut upstream: Version = upstream.parse().map_err(|_| invalid())?;
        upstream.build = Default::default();
        Ok(Self {
            upstream,
            port_revision,
        })
    }
}

/// Pin a Conan recipe revision in a registry source identity, not a version.
pub fn conan_revision_source(registry: &str, revision: &str) -> Result<SourceId, Error> {
    if registry.is_empty()
        || registry.contains('#')
        || revision.is_empty()
        || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(Error::Index(
            "invalid Conan registry or recipe revision".into(),
        ));
    }
    format!("registry+conan+{registry}#{revision}")
        .parse()
        .map_err(|error: dorn_core::Error| Error::Index(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_port_revisions_numerically_after_semver_precedence() {
        let key = |s: &str| s.parse::<VcpkgSemver>().unwrap();
        assert_eq!(key("1.3.1+build"), key("1.3.1#0"));
        assert!(key("1.3.1-alpha#99") < key("1.3.1"));
        assert!(key("1.3.1#2") < key("1.3.1#10"));
        assert!(key("1.3.1#10") < key("1.3.2"));
        for invalid in ["", "1.2#2", "1.2.3#", "1.2.3#-1", "1.2.3#4294967296"] {
            assert!(invalid.parse::<VcpkgSemver>().is_err());
        }
    }

    #[test]
    fn pins_conan_revisions_in_source_identity() {
        let source = conan_revision_source("https://conan.example/", "012abc").unwrap();
        assert_eq!(
            source.to_string(),
            "registry+conan+https://conan.example/#012abc"
        );
        assert_ne!(
            source,
            conan_revision_source("https://conan.example/", "def").unwrap()
        );
        assert!(conan_revision_source("https://conan.example/", "").is_err());
    }
}
