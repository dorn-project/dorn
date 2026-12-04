use boba_core::{
    DependencySpec, Digest, PackageBuild, PackageId, PackageName, PackageSummary, SourceId,
};
use serde::Deserialize;

use super::VcpkgSemver;
use crate::Error;

#[derive(Deserialize)]
struct Versions {
    versions: Vec<VersionEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct VersionEntry {
    version_semver: Option<String>,
    #[serde(default)]
    port_version: u32,
    git_tree: String,
}

impl VersionEntry {
    fn key(&self) -> Result<VcpkgSemver, Error> {
        let version = self
            .version_semver
            .as_deref()
            .ok_or_else(|| invalid("only version-semver ports can be mapped"))?;
        format!("{version}#{}", self.port_version).parse()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Port {
    name: String,
    version_semver: String,
    #[serde(default)]
    port_version: u32,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    features: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    default_features: Vec<String>,
    supports: Option<String>,
}

fn invalid(message: impl std::fmt::Display) -> Error {
    Error::Index(format!("vcpkg: {message}"))
}

/// Maps one selected SemVer port and its caller-verified upstream archive.
/// The foreign key is separate from Boba's SemVer version.
pub fn summarize(
    registry: &str,
    name: &str,
    selected: &VcpkgSemver,
    versions_json: &str,
    load_port: impl FnOnce(&str) -> Result<(String, Digest), Error>,
) -> Result<PackageSummary, Error> {
    if registry.contains('#') {
        return Err(invalid("registry URL already has a fragment"));
    }
    let base: SourceId = format!("registry+vcpkg+{registry}")
        .parse()
        .map_err(invalid)?;
    let versions: Versions = serde_json::from_str(versions_json).map_err(invalid)?;
    let mut matching = versions
        .versions
        .into_iter()
        .filter(|entry| entry.key().is_ok_and(|key| key == *selected));
    let entry = matching
        .next()
        .ok_or_else(|| invalid("selected version is missing"))?;
    if matching.next().is_some()
        || entry.git_tree.len() != 40
        || !entry.git_tree.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid("duplicate version or invalid Git tree ID"));
    }
    let (json, checksum) = load_port(&entry.git_tree)?;
    let port: Port = serde_json::from_str(&json).map_err(invalid)?;
    if port.name != name
        || format!("{}#{}", port.version_semver, port.port_version).parse::<VcpkgSemver>()?
            != *selected
    {
        return Err(invalid("vcpkg.json does not match the versions database"));
    }
    if port.supports.is_some() || !port.features.is_empty() || !port.default_features.is_empty() {
        return Err(invalid(
            "conditional or featureful ports need the full adapter",
        ));
    }
    let dependencies = port
        .dependencies
        .into_iter()
        .map(|name| {
            Ok(DependencySpec {
                name: package_name(&name)?,
                source: base.clone(),
                req: "*".parse().expect("valid version requirement"),
                cfg: None,
                features: Vec::new(),
                optional: false,
                default_features: true,
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(PackageSummary {
        id: PackageId {
            name: package_name(name)?,
            version: selected.upstream.clone(),
            source: format!("{base}#{}", entry.git_tree.to_ascii_lowercase())
                .parse()
                .map_err(invalid)?,
        },
        checksum,
        sha256: None,
        download_url: None,
        dependencies,
        features: Default::default(),
        build: PackageBuild {
            backend: "vcpkg-overlay-required".into(),
            options: Default::default(),
        },
        language: None,
    })
}

fn package_name(name: &str) -> Result<PackageName, Error> {
    if name.contains('/') {
        return Err(invalid("port names cannot contain slashes"));
    }
    format!("vcpkg/{name}").parse().map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a_selected_port_revision_and_checks_metadata() {
        let selected = "1.3.1#10".parse().unwrap();
        let tree = "0123456789012345678901234567890123456789";
        let versions = format!(
            r#"{{"versions":[{{"version-semver":"1.3.1","port-version":10,"git-tree":"{tree}"}}]}}"#
        );
        let map = |json: &str| {
            summarize("https://example.test", "zlib", &selected, &versions, |id| {
                assert_eq!(id, tree);
                Ok((json.into(), Digest::of(b"upstream")))
            })
        };
        let summary = map(
            r#"{"name":"zlib","version-semver":"1.3.1","port-version":10,"dependencies":["base"]}"#,
        )
        .unwrap();
        assert_eq!(summary.id.name.to_string(), "vcpkg/zlib");
        assert!(summary.id.source.to_string().ends_with(tree));
        assert_eq!(summary.dependencies[0].name.to_string(), "vcpkg/base");
        assert_eq!(summary.checksum, Digest::of(b"upstream"));
        assert!(map(r#"{"name":"zlib","version-semver":"1.3.1","port-version":2}"#).is_err());
        assert!(map(r#"{"name":"zlib","version-semver":"1.3.1","port-version":10,"dependencies":[{"name":"base","host":true}]}"#).is_err());
    }
}
