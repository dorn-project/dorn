use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use boba_cas::LocalCas;
use boba_core::{
    DependencySpec, Digest, PackageBuild, PackageId, PackageName, PackageSummary, SourceId,
    Version, VersionReq, cfg::CfgExpr,
};
use serde::Deserialize;

use crate::{Error, Registry};

pub struct LocalRegistry {
    root: PathBuf,
    source: SourceId,
    url: String,
    keys: Vec<ed25519_dalek::VerifyingKey>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    index: u32,
    protocol: String,
    url: String,
    #[serde(default)]
    keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    version: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub version: Version,
    pub checksum: Digest,
    pub archive: String,
    #[serde(default)]
    pub yanked: bool,
    pub language: Option<String>,
    #[serde(default)]
    dependency: Vec<Dependency>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    build: PackageBuild,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Dependency {
    name: PackageName,
    req: VersionReq,
    source: Option<SourceId>,
    cfg: Option<CfgExpr>,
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

impl LocalRegistry {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, Error> {
        Self::open_pinned(root, &[])
    }

    pub fn open_pinned(root: impl AsRef<Path>, pins: &[String]) -> Result<Self, Error> {
        let root = fs::canonicalize(root.as_ref())?;
        let (source, url) = parse_config(&fs::read_to_string(inside(&root, "config.toml")?)?)?;
        Ok(Self {
            root,
            source,
            url,
            keys: crate::signing::keys(pins)?,
        })
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    fn entries(&self, name: &PackageName) -> Result<Vec<Entry>, Error> {
        let path = match inside(&self.root, &format!("index/{name}.toml")) {
            Ok(path) => path,
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let text = fs::read_to_string(path)?;
        if !self.keys.is_empty() {
            let relative = format!("index/{name}.toml");
            let signature = match inside(&self.root, &format!("{relative}.sig")) {
                Ok(path) => Some(fs::read(path)?),
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            crate::signing::verify(&self.keys, &relative, text.as_bytes(), signature.as_deref())?;
        }
        parse_entries(&text, name, validate_archive)
    }
}

pub(super) fn parse_config(input: &str) -> Result<(SourceId, String), Error> {
    let config: Config = toml::from_str(input)?;
    crate::signing::keys(&config.keys)?;
    if config.index != 1 || config.protocol != "boba" {
        return Err(Error::Index(
            "expected index = 1 and protocol = 'boba'".into(),
        ));
    }
    let source = format!("registry+boba+{}", config.url)
        .parse()
        .map_err(|error: boba_core::Error| Error::Index(error.to_string()))?;
    Ok((source, config.url))
}

pub(super) fn parse_entries(
    input: &str,
    name: &PackageName,
    archive: impl Fn(&str) -> Result<(), Error>,
) -> Result<Vec<Entry>, Error> {
    let mut index: Index = toml::from_str(input)?;
    let mut versions = BTreeSet::new();
    for entry in &index.version {
        if !versions.insert(&entry.version) {
            return Err(Error::Index(format!(
                "duplicate version {} for {name}",
                entry.version
            )));
        }
        archive(&entry.archive)?;
    }
    index.version.sort_by(|a, b| a.version.cmp(&b.version));
    Ok(index.version)
}

pub(super) fn validate_archive(path: &str) -> Result<(), Error> {
    if SourceId::path(path).is_err()
        || path == "."
        || path.contains(['<', '>', '"', '|', '?', '*'])
        || path.split('/').any(|part| part.ends_with(['.', ' ']))
    {
        return Err(Error::Index(format!("invalid archive path: {path}")));
    }
    Ok(())
}

fn inside(root: &Path, path: &str) -> Result<PathBuf, Error> {
    let path = fs::canonicalize(root.join(path))?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(Error::Index(format!(
            "not a registry file below its root: {}",
            path.display()
        )));
    }
    Ok(path)
}

impl Registry for LocalRegistry {
    fn name(&self) -> &str {
        &self.url
    }

    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        Ok(self
            .entries(name)?
            .into_iter()
            .filter(|entry| !entry.yanked)
            .map(|entry| entry.summary(&self.source, name))
            .collect())
    }

    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        Ok(self.exact(id)?.summary(&self.source, &id.name))
    }

    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error> {
        let entry = self.exact(id)?;
        if entry.checksum != *expected {
            return Err(Error::Checksum {
                expected: *expected,
                actual: entry.checksum,
            });
        }
        let file = File::open(inside(&self.root, &entry.archive)?)?;
        cas.put_reader_expect(file, expected)?;
        Ok(entry.checksum)
    }
}

impl Entry {
    pub fn summary(self, source: &SourceId, name: &PackageName) -> PackageSummary {
        PackageSummary {
            id: PackageId {
                name: name.clone(),
                version: self.version,
                source: source.clone(),
            },
            checksum: self.checksum,
            dependencies: self
                .dependency
                .into_iter()
                .map(|dep| DependencySpec {
                    name: dep.name,
                    source: dep.source.unwrap_or_else(|| source.clone()),
                    req: dep.req,
                    cfg: dep.cfg,
                    features: dep.features,
                    optional: dep.optional,
                    default_features: dep.default_features,
                })
                .collect(),
            features: self.features,
            build: self.build,
            language: self.language,
        }
    }
}

impl LocalRegistry {
    fn exact(&self, id: &PackageId) -> Result<Entry, Error> {
        if id.source == self.source {
            if let Some(entry) = self
                .entries(&id.name)?
                .into_iter()
                .find(|entry| entry.version == id.version)
            {
                return Ok(entry);
            }
        }
        Err(Error::MissingSource(id.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sorted_versions_and_imports_only_verified_archives() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        fs::create_dir_all(root.join("index/vendor")).unwrap();
        fs::write(
            root.join("config.toml"),
            "index = 1\nprotocol = 'boba'\nurl = 'https://packages.example/'",
        )
        .unwrap();
        let bytes = b"archive";
        let digest = Digest::of(bytes);
        let entries = format!(
            r#"
[[version]]
version = "2.0.0"
checksum = "{digest}"
archive = "zlib.tar"
build = {{ backend = "cmake", options = {{ shared = "ON" }} }}
[[version.dependency]]
name = "vendor/dep"
req = "1"
cfg = "cfg(windows)"
default-features = false
[version.features]
extras = ["dep"]
[[version]]
version = "3.0.0"
checksum = "{digest}"
archive = "zlib.tar"
yanked = true
[[version]]
version = "1.0.0"
checksum = "{digest}"
archive = "zlib.tar"
"#
        );
        let index = root.join("index/vendor/zlib.toml");
        fs::write(&index, &entries).unwrap();
        fs::write(root.join("zlib.tar"), b"wrong").unwrap();
        let registry = LocalRegistry::open(&root).unwrap();
        assert_eq!(
            registry.source().to_string(),
            "registry+boba+https://packages.example/"
        );
        let versions = registry.versions(&"vendor/zlib".parse().unwrap()).unwrap();
        assert_eq!(
            versions
                .iter()
                .map(|p| p.id.version.major)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        let dependency = &versions[1].dependencies[0];
        assert_eq!(&dependency.source, registry.source());
        assert!(!dependency.default_features);
        assert_eq!(&versions[1].features["extras"], &["dep"]);
        assert_eq!(versions[1].build.options["shared"], "ON");
        assert_eq!(versions[0].build, PackageBuild::default());
        assert!(
            registry
                .versions(&"missing".parse().unwrap())
                .unwrap()
                .is_empty()
        );
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        assert!(matches!(
            registry.fetch_source(&versions[0].id, &digest, &cas),
            Err(Error::Cas(boba_cas::Error::DigestMismatch { .. }))
        ));
        assert!(!cas.contains(&digest));
        fs::write(root.join("zlib.tar"), bytes).unwrap();
        assert_eq!(
            registry
                .fetch_source(&versions[0].id, &digest, &cas)
                .unwrap(),
            digest
        );
        assert_eq!(cas.read(&digest).unwrap(), bytes);
        let mut yanked = versions[0].id.clone();
        yanked.version = Version::new(3, 0, 0);
        assert_eq!(registry.package(&yanked).unwrap().checksum, digest);
        let other = Digest::of(b"nonmatching lock");
        assert!(matches!(
            registry.fetch_source(&yanked, &other, &cas),
            Err(Error::Checksum { .. })
        ));
        fs::write(&index, entries.replace("zlib.tar", "../outside.tar")).unwrap();
        assert!(matches!(
            registry.versions(&"vendor/zlib".parse().unwrap()),
            Err(Error::Index(_))
        ));
    }
}
