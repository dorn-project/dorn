//! Static indexes behind `boba_registry::ForeignRegistry`. Releases whose static
//! conversion produces any warning are reported unusable and need a reviewed overlay.

use std::collections::BTreeMap;

use boba_core::{DependencySpec, PackageBuild, SourceId, Version};
use boba_registry::{
    Error as RegistryError, ForeignIndex, ForeignPin, ForeignRelease, ReadFile,
    foreign::VcpkgSemver,
};
use serde::Deserialize;
use toml::Value;

use crate::{
    Ecosystem, Import, conan,
    port::{self, ConanData, ConanUrls},
    project::Dependency,
    vcpkg,
};

type Releases = Vec<(String, Result<ForeignRelease, String>)>;

/// ConanCenter repository layout: `recipes/<name>/config.yml` plus
/// `recipes/<name>/<folder>/{conanfile.py,conandata.yml}`.
pub struct ConanCenter;

/// vcpkg filesystem registry layout: `versions/<c>-/<port>.json` entries with
/// `"path": "$/..."` pointing at a port directory.
pub struct VcpkgFilesystem;

fn upstream(ecosystem: Ecosystem) -> Import {
    Import {
        ecosystem,
        registry: String::new(),
        mappings: BTreeMap::new(),
        upstream: true,
        warnings: Vec::new(),
    }
}

fn index(error: impl std::fmt::Display) -> RegistryError {
    RegistryError::Index(error.to_string())
}

fn required(read: &ReadFile<'_>, path: &str) -> Result<String, RegistryError> {
    read(path)?.ok_or_else(|| RegistryError::Index(format!("missing {path}")))
}

fn specs(deps: Vec<Dependency>, source: &SourceId) -> Result<Vec<DependencySpec>, String> {
    deps.into_iter()
        .map(|dep| {
            Ok(DependencySpec {
                name: dep.name,
                source: source.clone(),
                cfg: dep
                    .cfg
                    .map(|cfg| cfg.parse())
                    .transpose()
                    .map_err(|error: boba_core::Error| error.to_string())?,
                req: dep.req,
                features: dep.features,
                optional: false,
                default_features: dep.default_features,
            })
        })
        .collect()
}

/// Static data shared by every version of one Conan recipe folder.
struct ConanFolder {
    data: ConanData,
    recipe: Result<(Vec<DependencySpec>, &'static str), String>,
}

fn conan_folder(
    port: &str,
    dir: &str,
    source: &SourceId,
    read: &ReadFile<'_>,
) -> Result<ConanFolder, RegistryError> {
    let text = required(read, &format!("{dir}/conanfile.py"))?;
    let data = serde_yaml_ng::from_str(&required(read, &format!("{dir}/conandata.yml"))?)
        .map_err(index)?;
    let mut import = upstream(Ecosystem::Conan);
    let deps = conan::dependencies(&mut import, &text, true);
    // Python allows spaces, as in `def source (self)` or `configure(variables = {...})`.
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let recipe = if conan::attribute(&text, "name").is_some_and(|name| name != port) {
        Err(format!("{dir}/conanfile.py names a different package"))
    } else if let Some(construct) = [
        "def source(",
        ".variables",
        ".cache_variables",
        ".preprocessor_definitions",
        "build_script_folder",
        "src_folder",
        "variables=",
    ]
    .into_iter()
    .find(|construct| compact.contains(&construct.replace(' ', "")))
    {
        Err(format!("conanfile.py uses imperative {construct:?}"))
    } else if text
        .lines()
        .any(|line| line.contains("copy(") && !line.contains("\"licenses\""))
    {
        Err("conanfile.py copies files outside CMake install rules".into())
    } else if !import.warnings.is_empty() {
        Err(import.warnings.join("; "))
    } else {
        conan::backend(&text)
            .ok_or_else(|| "conanfile.py has no static CMake or Meson layout".into())
            .and_then(|backend| Ok((specs(deps, source)?, backend)))
    };
    Ok(ConanFolder { data, recipe })
}

fn conan_release(raw: &str, folder: &ConanFolder) -> Result<ForeignRelease, String> {
    let (dependencies, backend) = folder.recipe.clone()?;
    let version =
        crate::numeric_semver(raw).ok_or_else(|| "Conan version is not SemVer".to_owned())?;
    let source = folder
        .data
        .sources
        .get(raw)
        .ok_or_else(|| "conandata.yml has no source".to_owned())?;
    if folder.data.patches.contains_key(raw) {
        return Err("conandata.yml patches are not applied".into());
    }
    let url = match &source.url {
        ConanUrls::Single(url) => url,
        ConanUrls::Mirrors(urls) => urls
            .first()
            .ok_or_else(|| "empty Conan source URL list".to_owned())?,
    };
    let checked = port::https(url).map_err(|error| error.to_string())?;
    if port::archive_extension(checked.path()).is_none() {
        return Err(format!("unsupported source archive format: {url}"));
    }
    if !port::hex(&source.sha256, 64) {
        return Err("invalid SHA-256".into());
    }
    Ok(ForeignRelease {
        version,
        url: url.clone(),
        pin: ForeignPin::Sha256(source.sha256.clone()),
        dependencies,
        build: PackageBuild {
            backend: backend.into(),
            options: BTreeMap::new(),
        },
    })
}

impl ForeignIndex for ConanCenter {
    fn releases(
        &self,
        port: &str,
        source: &SourceId,
        read: &ReadFile<'_>,
    ) -> Result<Releases, RegistryError> {
        #[derive(Deserialize)]
        struct Config {
            versions: BTreeMap<String, Folder>,
        }
        #[derive(Deserialize)]
        struct Folder {
            folder: String,
        }
        let Some(config) = read(&format!("recipes/{port}/config.yml"))? else {
            return Ok(Vec::new());
        };
        let config: Config = serde_yaml_ng::from_str(&config).map_err(index)?;
        let mut folders = BTreeMap::new();
        let mut seen = BTreeMap::new();
        let mut releases = Vec::new();
        for (raw, Folder { folder }) in config.versions {
            if !folders.contains_key(&folder) {
                let dir = format!("recipes/{port}/{folder}");
                let parsed = match conan_folder(port, &dir, source, read) {
                    Ok(parsed) => Ok(parsed),
                    // A broken folder only makes its own versions unusable.
                    Err(RegistryError::Index(reason)) => Err(reason),
                    Err(error) => return Err(error),
                };
                folders.insert(folder.clone(), parsed);
            }
            let release = folders[&folder]
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|folder| conan_release(&raw, folder))
                .and_then(|release| match seen.get(&release.version) {
                    // Equivalent spellings such as `1.2` and `1.2.0`: keep the first.
                    Some(first) => Err(format!("duplicates version {first}")),
                    None => {
                        seen.insert(release.version.clone(), raw.clone());
                        Ok(release)
                    }
                });
            releases.push((raw, release));
        }
        Ok(releases)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct VcpkgEntry {
    version_semver: Option<String>,
    version: Option<String>,
    version_string: Option<String>,
    version_date: Option<String>,
    #[serde(default)]
    port_version: u32,
    path: Option<String>,
    git_tree: Option<String>,
}

fn vcpkg_release(
    port: &str,
    key: &VcpkgSemver,
    entry: &VcpkgEntry,
    source: &SourceId,
    read: &ReadFile<'_>,
) -> Result<Result<ForeignRelease, String>, RegistryError> {
    let Some(dir) = entry
        .path
        .as_deref()
        .and_then(|path| path.strip_prefix("$/"))
    else {
        return Ok(Err(match entry.git_tree {
            Some(_) => "git-tree entries need a Git registry; export a filesystem registry",
            None => "version entry has no $/ path",
        }
        .into()));
    };
    let manifest = required(read, &format!("{dir}/vcpkg.json"))?;
    let portfile = required(read, &format!("{dir}/portfile.cmake"))?;
    let meta: vcpkg::Metadata = serde_json::from_str(&manifest).map_err(index)?;
    let parsed = meta
        .raw_version()
        .and_then(|raw| format!("{raw}#{}", meta.port_version).parse().ok());
    if meta.name.as_deref() != Some(port) || parsed.as_ref() != Some(key) {
        return Err(RegistryError::Index(format!(
            "{dir}/vcpkg.json does not match {port} {}#{}",
            key.upstream, key.port_revision
        )));
    }
    let mut import = upstream(Ecosystem::Vcpkg);
    let converted = port::vcpkg_port(&mut import, &manifest, &portfile);
    Ok((|| {
        let port = converted.map_err(|error| error.to_string())?;
        if !import.warnings.is_empty() {
            return Err(import.warnings.join("; "));
        }
        let backend = port
            .backend
            .ok_or("portfile has no static vcpkg_cmake_configure or vcpkg_configure_meson")?;
        let release = port.versions.into_iter().next().ok_or("no static source")?;
        port::https(&release.url).map_err(|error| error.to_string())?;
        let mut version = key.upstream.clone();
        version.build = format!("port.{}", key.port_revision)
            .parse()
            .map_err(|error: semver::Error| error.to_string())?;
        Ok(ForeignRelease {
            version,
            url: release.url,
            pin: ForeignPin::Sha512(release.checksum),
            dependencies: specs(port.deps, source)?,
            build: PackageBuild {
                backend: backend.into(),
                options: port
                    .options
                    .into_iter()
                    .filter_map(|(key, value)| match value {
                        Value::String(value) => Some((key, value)),
                        _ => None,
                    })
                    .collect(),
            },
        })
    })())
}

impl ForeignIndex for VcpkgFilesystem {
    fn releases(
        &self,
        port: &str,
        source: &SourceId,
        read: &ReadFile<'_>,
    ) -> Result<Releases, RegistryError> {
        #[derive(Deserialize)]
        struct Versions {
            versions: Vec<VcpkgEntry>,
        }
        let Some(first) = port.chars().next() else {
            return Ok(Vec::new());
        };
        let Some(text) = read(&format!("versions/{first}-/{port}.json"))? else {
            return Ok(Vec::new());
        };
        let versions: Versions = serde_json::from_str(&text).map_err(index)?;
        let mut releases = Vec::new();
        // Boba versions carry no port revision, so only the newest revision per upstream version is listed.
        let mut newest = BTreeMap::<Version, (VcpkgSemver, String, VcpkgEntry)>::new();
        for entry in versions.versions {
            let raw = entry.version_semver.as_deref().or(entry.version.as_deref());
            let spelling = format!(
                "{}#{}",
                raw.or(entry.version_string.as_deref())
                    .or(entry.version_date.as_deref())
                    .unwrap_or("?"),
                entry.port_version
            );
            match raw.and_then(|raw| format!("{raw}#{}", entry.port_version).parse().ok()) {
                Some(key) => {
                    let key: VcpkgSemver = key;
                    if newest
                        .get(&key.upstream)
                        .is_none_or(|(given, _, _)| *given < key)
                    {
                        newest.insert(key.upstream.clone(), (key, spelling, entry));
                    }
                }
                None => releases.push((
                    spelling,
                    Err("vcpkg version scheme has no SemVer order".into()),
                )),
            }
        }
        for (key, spelling, entry) in newest.into_values() {
            let release = match vcpkg_release(port, &key, &entry, source, read) {
                Ok(release) => release,
                // A broken port directory only makes its own release unusable.
                Err(RegistryError::Index(reason)) => Err(reason),
                Err(error) => return Err(error),
            };
            releases.push((spelling, release));
        }
        Ok(releases)
    }
}

#[cfg(test)]
mod tests;
