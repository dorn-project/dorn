//! Parses project manifests. Does not evaluate target conditions or resolve dependencies.

use std::{collections::BTreeMap, fs, path::Path, str::FromStr};

use dorn_core::{DependencySpec, PackageName, SourceId, Target, Version, VersionReq, cfg::CfgExpr};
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
#[serde(try_from = "ManifestData")]
pub struct Manifest {
    pub package: Package,
    pub registries: BTreeMap<String, SourceId>,
    pub registry_indexes: BTreeMap<String, String>,
    pub registry_keys: BTreeMap<String, Vec<String>>,
    /// Project-relative local Dorn registries with reviewed Conan/vcpkg replacements.
    pub registry_overlays: BTreeMap<String, String>,
    /// Aliases served by signed Git registry v1 snapshots; `registry_indexes` holds
    /// their fetch location and `registry_keys` their pinned Ed25519 keys.
    pub registry_git: BTreeMap<String, GitRegistry>,
    pub dependencies: BTreeMap<PackageName, Dependency>,
    pub features: BTreeMap<String, Vec<String>>,
    pub target: BTreeMap<CfgExpr, TargetDependencies>,
    pub build: Option<Build>,
    pub workspace: Option<Workspace>,
    pub cache: Option<Cache>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Cache {
    pub remote: String,
    #[serde(default)]
    pub trusted_keys: Vec<String>,
}

/// Local Git registry update policy; never recorded in lockfiles.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitRegistry {
    pub reference: String,
    pub minimum_sequence: u64,
}

/// Registry identity and Git location used when `default` is configured as a Git registry.
pub const DORN_PROJECT_REGISTRY: &str = "https://github.com/dorn-project/registry";
pub const DORN_PROJECT_REGISTRY_GIT: &str = "https://github.com/dorn-project/registry.git";
/// Compiled-in trust roots for [`DORN_PROJECT_REGISTRY`]; project `trusted-keys` replace them.
/// shortcut: staging key until the first public release, then rotate to the production pin.
pub const DORN_PROJECT_REGISTRY_KEYS: &[&str] =
    &["ed25519:OtVgZA/peG392KjnWA4lflSRcnplOwTCcMcQGgXsUpg="];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestData {
    package: Package,
    #[serde(default)]
    registries: BTreeMap<String, RegistryData>,
    #[serde(default)]
    dependencies: BTreeMap<PackageName, DependencyData>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    target: BTreeMap<String, TargetData>,
    build: Option<Build>,
    workspace: Option<Workspace>,
    cache: Option<Cache>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryData {
    #[serde(default = "dorn_protocol")]
    protocol: String,
    url: Option<String>,
    index: Option<String>,
    #[serde(default, rename = "trusted-keys")]
    trusted_keys: Vec<String>,
    overlay: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    #[serde(rename = "minimum-sequence")]
    minimum_sequence: Option<u64>,
}

fn dorn_protocol() -> String {
    "dorn".into()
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
    #[serde(default = "tier1_targets")]
    pub targets: Vec<Target>,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

fn tier1_targets() -> Vec<Target> {
    Target::TIER1.to_vec()
}

#[derive(Debug)]
pub enum Dependency {
    Version(VersionReq),
    Detailed(DetailedDependency),
}

#[derive(Debug)]
pub struct DetailedDependency {
    pub version: VersionReq,
    pub source: SourceId,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DependencyData {
    Version(VersionReq),
    Detailed(DetailData),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct DetailData {
    version: Option<VersionReq>,
    registry: Option<String>,
    git: Option<String>,
    rev: Option<String>,
    path: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    #[serde(default)]
    optional: bool,
    #[serde(default = "enabled")]
    default_features: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Debug)]
pub struct TargetDependencies {
    pub dependencies: BTreeMap<PackageName, Dependency>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetData {
    #[serde(default)]
    dependencies: BTreeMap<PackageName, DependencyData>,
}

impl TryFrom<ManifestData> for Manifest {
    type Error = String;

    fn try_from(data: ManifestData) -> Result<Self, String> {
        if data.package.targets.is_empty() {
            return Err("package.targets must cover at least one target".into());
        }
        let mut registries = BTreeMap::from([("default".into(), SourceId::default_registry())]);
        let mut registry_indexes = BTreeMap::new();
        let mut registry_keys = BTreeMap::new();
        let mut registry_overlays = BTreeMap::new();
        let mut registry_git = BTreeMap::new();
        for (alias, mut registry) in data.registries {
            if registry.protocol == "git" {
                let default = alias == "default";
                let url = match registry.url.take() {
                    Some(url) => url,
                    None if default => DORN_PROJECT_REGISTRY.into(),
                    None => return Err(format!("registry '{alias}' requires url")),
                };
                if !url.starts_with("https://") {
                    return Err(format!(
                        "Git registry '{alias}' identity must be an HTTPS URL"
                    ));
                }
                let reference = registry
                    .reference
                    .unwrap_or_else(|| "refs/heads/main".into());
                if !reference.starts_with("refs/") || reference.contains("..") {
                    return Err(format!(
                        "Git registry '{alias}' ref must be a full refs/ name"
                    ));
                }
                if registry.trusted_keys.is_empty() && url == DORN_PROJECT_REGISTRY {
                    registry.trusted_keys = DORN_PROJECT_REGISTRY_KEYS
                        .iter()
                        .map(|&key| key.into())
                        .collect();
                }
                if registry.trusted_keys.is_empty() || registry.overlay.is_some() {
                    return Err(format!(
                        "Git registry '{alias}' requires trusted-keys and forbids overlay"
                    ));
                }
                let index = registry.index.unwrap_or_else(|| {
                    if default && url == DORN_PROJECT_REGISTRY {
                        DORN_PROJECT_REGISTRY_GIT.into()
                    } else {
                        url.clone()
                    }
                });
                registry.url = Some(url);
                registry.index = Some(index);
                registry.protocol = "dorn".into();
                registry_git.insert(
                    alias.clone(),
                    GitRegistry {
                        reference,
                        minimum_sequence: registry.minimum_sequence.unwrap_or(0),
                    },
                );
            } else if registry.reference.is_some() || registry.minimum_sequence.is_some() {
                return Err(format!(
                    "ref and minimum-sequence require the Git protocol for registry '{alias}'"
                ));
            } else if alias == "default" {
                return Err(
                    "registry alias 'default' may only be redefined as a Git registry".into(),
                );
            }
            let Some(url) = registry.url else {
                return Err(format!("registry '{alias}' requires url"));
            };
            if !matches!(registry.protocol.as_str(), "dorn" | "conan" | "vcpkg") {
                return Err(format!(
                    "unsupported protocol for registry '{alias}': {}",
                    registry.protocol
                ));
            }
            if registry.protocol != "dorn" && !registry.trusted_keys.is_empty() {
                return Err(format!(
                    "trusted-keys requires the Dorn protocol for registry '{alias}'"
                ));
            }
            let source = if registry.protocol == "dorn"
                && registry.index.is_none()
                && !url.contains("://")
                && !url.is_empty()
            {
                SourceId::Registry {
                    protocol: dorn_core::RegistryProtocol::Dorn,
                    url,
                }
            } else {
                format!("registry+{}+{}", registry.protocol, url)
                    .parse::<SourceId>()
                    .map_err(|error| format!("registry '{alias}': {error}"))?
            };
            if let Some(index) = registry.index {
                if index.starts_with("http://")
                    || index.starts_with("https://")
                    || index.starts_with("file://")
                {
                    format!("registry+dorn+{index}")
                        .parse::<SourceId>()
                        .map_err(|error| format!("registry '{alias}' index: {error}"))?;
                } else if !(registry_git.contains_key(&alias) && index.contains("://")) {
                    SourceId::path(&index)
                        .map_err(|error| format!("registry '{alias}' index: {error}"))?;
                }
                registry_indexes.insert(alias.clone(), index);
            }
            if let Some(overlay) = registry.overlay {
                if registry.protocol == "dorn" {
                    return Err(format!(
                        "overlay requires the Conan or vcpkg protocol for registry '{alias}'"
                    ));
                }
                SourceId::path(&overlay)
                    .map_err(|error| format!("registry '{alias}' overlay: {error}"))?;
                registry_overlays.insert(alias.clone(), overlay);
            }
            registry_keys.insert(alias.clone(), registry.trusted_keys);
            registries.insert(alias, source);
        }
        let dependencies = resolve_dependencies(data.dependencies, &registries)?;
        let mut target = BTreeMap::new();
        for (condition, config) in data.target {
            let condition = condition
                .parse::<CfgExpr>()
                .map_err(|error| error.to_string())?;
            let dependencies = resolve_dependencies(config.dependencies, &registries)?;
            if target
                .insert(condition.clone(), TargetDependencies { dependencies })
                .is_some()
            {
                return Err(format!("duplicate target condition: {condition}"));
            }
        }
        Ok(Self {
            package: data.package,
            registries,
            registry_indexes,
            registry_keys,
            registry_overlays,
            registry_git,
            workspace: data.workspace,
            cache: data.cache,
            dependencies,
            features: data.features,
            target,
            build: data.build,
        })
    }
}

fn resolve_dependencies(
    dependencies: BTreeMap<PackageName, DependencyData>,
    registries: &BTreeMap<String, SourceId>,
) -> Result<BTreeMap<PackageName, Dependency>, String> {
    dependencies
        .into_iter()
        .map(|(name, dep)| {
            let dep = match dep {
                DependencyData::Version(req) => Dependency::Version(req),
                DependencyData::Detailed(detail) => Dependency::Detailed(
                    detail
                        .resolve(registries)
                        .map_err(|error| format!("dependency '{name}': {error}"))?,
                ),
            };
            Ok((name, dep))
        })
        .collect()
}

impl DetailData {
    fn resolve(
        self,
        registries: &BTreeMap<String, SourceId>,
    ) -> Result<DetailedDependency, String> {
        let source = match (self.registry, self.git, self.rev, self.path) {
            (None, None, None, None) => registries["default"].clone(),
            (Some(alias), None, None, None) => registries
                .get(&alias)
                .cloned()
                .ok_or_else(|| format!("unknown registry alias '{alias}'"))?,
            (None, Some(url), Some(rev), None) if !rev.contains('#') => format!("git+{url}#{rev}")
                .parse::<SourceId>()
                .map_err(|error| error.to_string())?,
            (None, None, None, Some(path)) => {
                SourceId::path(&path).map_err(|error| error.to_string())?
            }
            _ => return Err("expected at most one source: registry, git with rev, or path".into()),
        };
        let version = match self.version {
            Some(version) => version,
            None if matches!(source, SourceId::Registry { .. }) => {
                return Err("registry dependencies require version".into());
            }
            None => VersionReq::STAR,
        };
        Ok(DetailedDependency {
            version,
            source,
            features: self.features,
            optional: self.optional,
            default_features: self.default_features,
        })
    }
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
    Recipe,
    Msbuild,
    /// Uses a declarative dorn-recipe when the backend is implemented.
    DornNative,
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

    /// Return all dependencies with their conditions, without selecting a target.
    pub fn dependencies(&self) -> Vec<DependencySpec> {
        self.dependencies
            .iter()
            .map(|(name, dep)| (name, dep, None))
            .chain(self.target.iter().flat_map(|(condition, target)| {
                target
                    .dependencies
                    .iter()
                    .map(move |(name, dep)| (name, dep, Some(condition)))
            }))
            .map(|(name, dep, condition)| {
                let (req, source, features, optional, default_features) = match dep {
                    Dependency::Version(req) => (
                        req.clone(),
                        self.registries["default"].clone(),
                        Vec::new(),
                        false,
                        true,
                    ),
                    Dependency::Detailed(detail) => (
                        detail.version.clone(),
                        detail.source.clone(),
                        detail.features.clone(),
                        detail.optional,
                        detail.default_features,
                    ),
                };
                DependencySpec {
                    name: name.clone(),
                    source,
                    cfg: condition.cloned(),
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
        assert_eq!(deps.len(), 3);
        assert_eq!(deps[0].name.to_string(), "fmt");
        assert_eq!(deps[0].features, ["header-only"]);
        assert!(deps[0].optional && !deps[0].default_features);
        assert!(!deps[1].optional && deps[1].default_features);
        assert!(deps[..2].iter().all(|dep| dep.cfg.is_none()));
        assert!(
            deps.iter()
                .all(|dep| dep.source == SourceId::default_registry())
        );
        let windows = "cfg(windows)".parse::<CfgExpr>().unwrap();
        assert_eq!(manifest.target[&windows].dependencies.len(), 1);
        assert_eq!(deps[2].name.to_string(), "win");
        assert_eq!(deps[2].cfg, Some(windows));
        assert_eq!(manifest.build.unwrap().backend, BuildBackend::Cmake);
    }

    #[test]
    fn accepts_minimal_and_rejects_invalid_manifests() {
        assert_eq!(
            Manifest::from_str(MINIMAL).unwrap().package.targets,
            Target::TIER1
        );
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
            format!("{MINIMAL}[target.windows.dependencies]\nwin = '*'"),
            format!("{MINIMAL}[target.'cfg(unknown)'.dependencies]\nwin = '*'"),
            format!(
                "{MINIMAL}[target.'cfg(windows)'.dependencies]\nwin = '*'\n[target.'cfg( windows )'.dependencies]\nother = '*'"
            ),
        ] {
            assert!(Manifest::from_str(&invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn resolves_named_and_local_sources_and_explicit_targets() {
        let manifest = Manifest::from_str(&format!(
            "{MINIMAL}{}",
            r#"
targets = ["aarch64-macos", "x86_64-windows-msvc"]

[registries]
foreign = { protocol = "conan", url = "https://conan.example/" }
ports = { protocol = "vcpkg", url = "https://ports.example/", index = "vendor/ports", overlay = "reviewed" }
main = { protocol = "dorn", url = "https://dorn.example/" }

[dependencies]
"madler/zlib" = "1.3"
"vendor/fmt" = { version = "10", registry = "foreign" }
git-only = { git = "https://git.example/only", rev = "123" }
path-only = { path = "vendor/package" }
explicit-path-version = { path = "vendor/other", version = "2" }
default-alias = { version = "1", registry = "default" }

[target.'cfg(windows)'.dependencies]
extra = { version = "2", registry = "ports" }
"#
        ))
        .unwrap();
        assert_eq!(
            manifest
                .package
                .targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["aarch64-macos", "x86_64-windows-msvc"]
        );
        assert_eq!(
            manifest.registries["main"].to_string(),
            "registry+dorn+https://dorn.example/"
        );
        let dependencies = manifest.dependencies();
        let dep = |name| {
            dependencies
                .iter()
                .find(|dep| dep.name.to_string() == name)
                .unwrap()
        };
        assert_eq!(dep("madler/zlib").source, SourceId::default_registry());
        assert_eq!(dep("default-alias").source, SourceId::default_registry());
        assert_eq!(
            dep("vendor/fmt").source.to_string(),
            "registry+conan+https://conan.example/"
        );
        assert_eq!(
            dep("git-only").source.to_string(),
            "git+https://git.example/only#123"
        );
        assert_eq!(dep("git-only").req, VersionReq::STAR);
        assert_eq!(dep("path-only").source.to_string(), "path+vendor/package");
        assert_eq!(dep("path-only").req, VersionReq::STAR);
        assert_eq!(
            dep("explicit-path-version").req,
            VersionReq::parse("2").unwrap()
        );
        assert_eq!(
            dep("extra").source.to_string(),
            "registry+vcpkg+https://ports.example/"
        );
        assert_eq!(dep("extra").cfg, Some("cfg(windows)".parse().unwrap()));
        assert_eq!(manifest.registry_indexes["ports"], "vendor/ports");
        assert_eq!(manifest.registry_overlays["ports"], "reviewed");
        assert!(!manifest.registry_overlays.contains_key("foreign"));
    }

    #[test]
    fn rejects_invalid_selectors_registry_tables_and_targets() {
        for invalid in [
            "targets = []",
            "targets = ['not a triple']",
            "[registries]\ndefault = {protocol = 'dorn', url = 'https://index.example/'}",
            "[registries]\nother = {protocol = 'custom', url = 'https://index.example/'}",
            "[registries]\nother = {protocol = 'dorn', url = ''}",
            "[registries]\nother = {protocol = 'dorn', url = 'https://index.example/', overlay = 'reviewed'}",
            "[registries]\nother = {protocol = 'vcpkg', url = 'https://index.example/', overlay = '../reviewed'}",
            "[registries]\nother = {protocol = 'dorn', url = 'https://fixture.example/', index = '../outside'}",
            "[dependencies]\na = {registry = 'default'}",
            "[dependencies]\na = {version = '1', registry = 'unknown'}",
            "[dependencies]\na = {version = '1', registry = 'default', path = 'vendor/a'}",
            "[dependencies]\na = {git = 'git.example/a'}",
            "[dependencies]\na = {path = 'vendor/a', rev = '123'}",
            "[dependencies]\na = {git = 'git.example/a', rev = 'r#1'}",
            "[dependencies]\na = {path = 'C:/vendor/a'}",
            "[dependencies]\na = {path = '../vendor/a'}",
            "[dependencies]\na = {}",
            "[target.'cfg(windows)'.dependencies]\na = {version = '1', registry = 'unknown'}",
            "[registries]\ndefault = {protocol = 'git', url = 'https://r.example/'}",
            "[registries]\nother = {protocol = 'git', trusted-keys = ['k']}",
            "[registries]\ndefault = {protocol = 'git', url = 'http://r.example/', trusted-keys = ['k']}",
            "[registries]\ndefault = {protocol = 'git', ref = 'main', trusted-keys = ['k']}",
            "[registries]\ndefault = {protocol = 'git', trusted-keys = ['k'], overlay = 'o'}",
        ] {
            assert!(
                Manifest::from_str(&format!("{MINIMAL}{invalid}")).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn git_default_registry_trusts_compiled_in_keys_unless_overridden() {
        let keys = |extra: &str| {
            let manifest = Manifest::from_str(&format!(
                "{MINIMAL}[registries]\ndefault = {{protocol = 'git'{extra}}}\n"
            ))
            .unwrap();
            manifest.registry_keys["default"].clone()
        };
        assert_eq!(keys(""), DORN_PROJECT_REGISTRY_KEYS);
        assert_eq!(keys(", trusted-keys = ['k']"), ["k"]);
    }

    #[test]
    fn git_registry_accepts_ssh_mirrors() {
        let manifest = Manifest::from_str(&format!(
            "{MINIMAL}[registries]\ndefault = {{protocol = 'git', index = 'ssh://git@mirror.example/registry.git'}}\n"
        ))
        .unwrap();
        assert_eq!(
            manifest.registry_indexes["default"],
            "ssh://git@mirror.example/registry.git"
        );
    }

    #[test]
    fn git_default_registry_uses_dorn_project_and_records_policy() {
        let manifest = Manifest::from_str(&format!(
            "{MINIMAL}{}",
            "[registries]\ndefault = {protocol = 'git', trusted-keys = ['k'], minimum-sequence = 3}\n[dependencies]\nzlib = '1'\n"
        ))
        .unwrap();
        let source = &manifest.registries["default"];
        assert_eq!(
            source.to_string(),
            format!("registry+dorn+{DORN_PROJECT_REGISTRY}")
        );
        assert_eq!(
            manifest.registry_git["default"],
            GitRegistry {
                reference: "refs/heads/main".into(),
                minimum_sequence: 3,
            }
        );
    }
}
