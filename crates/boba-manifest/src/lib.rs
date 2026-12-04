//! Parses project manifests. Does not evaluate target conditions or resolve dependencies.

use std::{collections::BTreeMap, fs, path::Path, str::FromStr};

use boba_core::{DependencySpec, PackageName, Version, VersionReq};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read manifest {path:?}: {source}")]
    Read {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("invalid manifest: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<PackageName, Dependency>,
    #[serde(default)]
    pub features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub target: BTreeMap<String, TargetDependencies>,
    pub build: Option<Build>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Package {
    pub name: PackageName,
    pub version: Version,
    pub description: Option<String>,
    pub license: Option<String>,
    pub c_standard: Option<String>,
    pub cxx_standard: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Dependency {
    Version(VersionReq),
    Detailed(DetailedDependency),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct DetailedDependency {
    pub version: VersionReq,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default = "enabled")]
    pub default_features: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDependencies {
    #[serde(default)]
    pub dependencies: BTreeMap<PackageName, Dependency>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub backend: BuildBackend,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum BuildBackend {
    Cmake,
    Meson,
    Autotools,
    Msbuild,
    BobaNative,
}

impl FromStr for Manifest {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self, Error> {
        Ok(toml::from_str(input)?)
    }
}

impl Manifest {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &str) -> Result<Self, Error> {
        input.parse()
    }

    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        fs::read_to_string(path)
            .map_err(|source| Error::Read {
                path: path.to_owned(),
                source,
            })?
            .parse()
    }

    /// Return unconditional dependencies; target conditions are left to the caller.
    pub fn dependencies(&self) -> Vec<DependencySpec> {
        self.dependencies
            .iter()
            .map(|(name, dep)| {
                let (req, features, optional, default_features) = match dep {
                    Dependency::Version(req) => (req.clone(), Vec::new(), false, true),
                    Dependency::Detailed(detail) => (
                        detail.version.clone(),
                        detail.features.clone(),
                        detail.optional,
                        detail.default_features,
                    ),
                };
                DependencySpec {
                    name: name.clone(),
                    req,
                    features,
                    optional,
                    default_features,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = "[package]\nname = 'demo'\nversion = '1.0.0'\n";

    #[test]
    fn parses_unconditional_and_target_dependencies() {
        let manifest = Manifest::from_str(&format!(
            "{MINIMAL}{}",
            r#"
[dependencies]
zlib = "^1"
fmt = { version = "10", features = ["header-only"], optional = true, default-features = false }

[features]
default = ["fmt"]

[target.'cfg(windows)'.dependencies]
win = "*"

[build]
backend = "cmake"
options = { BUILD_SHARED_LIBS = "OFF" }
"#
        ))
        .unwrap();
        let deps = manifest.dependencies();
        assert_eq!(deps.len(), 2);
        assert_eq!(deps[0].name.to_string(), "fmt");
        assert_eq!(deps[0].features, ["header-only"]);
        assert!(deps[0].optional && !deps[0].default_features);
        assert!(!deps[1].optional && deps[1].default_features);
        assert_eq!(manifest.target["cfg(windows)"].dependencies.len(), 1);
        assert_eq!(manifest.build.unwrap().backend, BuildBackend::Cmake);
    }

    #[test]
    fn accepts_minimal_and_rejects_invalid_manifests() {
        assert!(
            Manifest::from_str(MINIMAL)
                .unwrap()
                .dependencies()
                .is_empty()
        );
        for invalid in [
            "".into(),
            MINIMAL.replace("demo", "Invalid"),
            MINIMAL.replace("1.0.0", "no-version"),
            format!("{MINIMAL}extra = true"),
            format!("{MINIMAL}[dependencies]\nzlib = 'invalid'"),
            format!("{MINIMAL}[dependencies]\nzlib = {{ version = '*', unknown = true }}"),
            format!("{MINIMAL}[build]\nbackend = 'invalid'"),
            format!("{MINIMAL}[target.'cfg(windows)']\nunknown = true"),
        ] {
            assert!(Manifest::from_str(&invalid).is_err(), "{invalid:?}");
        }
    }
}
