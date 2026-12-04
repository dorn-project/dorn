//! Defines build keys and artifact indexes over CAS blobs. Does not produce artifacts or install them.

use std::{collections::BTreeMap, path::PathBuf};

use boba_core::{Digest, PackageId, SourceId};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BuildKey(Digest);

#[derive(Clone, Debug)]
pub struct BuildKeyInput {
    pub package: PackageId,
    pub source_checksum: Digest,
    pub abi_fingerprint: Digest,
    pub options: BTreeMap<String, String>,
    pub dependency_keys: Vec<BuildKey>,
}

impl BuildKey {
    pub fn compute(input: &BuildKeyInput) -> Self {
        let mut text = String::from("buildkey-v1\n");
        let mut line = |key: &str, value: &str| {
            text.push_str(key);
            text.push('=');
            text.extend(value.escape_default());
            text.push('\n');
        };
        line("package.name", &input.package.name.to_string());
        line("package.version", &input.package.version.to_string());
        match &input.package.source {
            SourceId::Registry { name } => line("source.registry", name),
            SourceId::Git { url, rev } => {
                line("source.git.url", url);
                line("source.git.rev", rev);
            }
            SourceId::Path(path) => match path.to_str() {
                Some(path) => line("source.path", path),
                None => {
                    line("source.path.encoding", std::env::consts::OS);
                    let mut encoded = String::new();
                    for byte in path.as_os_str().as_encoded_bytes() {
                        use std::fmt::Write as _;
                        let _ = write!(encoded, "{byte:02x}");
                    }
                    line("source.path.bytes", &encoded);
                }
            },
        }
        line("source-checksum", &input.source_checksum.to_string());
        line("abi-fingerprint", &input.abi_fingerprint.to_string());
        for (key, value) in &input.options {
            line("option.key", key);
            line("option.value", value);
        }
        let mut dependencies = input.dependency_keys.clone();
        dependencies.sort_unstable();
        for dependency in dependencies {
            line("dependency", &dependency.0.to_string());
        }
        Self(Digest::of(text.as_bytes()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactManifest {
    pub files: Vec<ArtifactFile>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactFile {
    /// Slash-separated relative path; the install boundary must validate it.
    pub path: String,
    pub digest: Digest,
    pub executable: bool,
}

pub trait BinaryCache {
    fn lookup(&self, key: &BuildKey) -> Result<Option<ArtifactManifest>, Error>;
    fn store(&self, key: &BuildKey, manifest: &ArtifactManifest) -> Result<(), Error>;
}

pub struct LocalBinaryCache {
    pub root: PathBuf,
}

impl BinaryCache for LocalBinaryCache {
    fn lookup(&self, _key: &BuildKey) -> Result<Option<ArtifactManifest>, Error> {
        Err(Error::Unimplemented("local binary cache lookup"))
    }

    fn store(&self, _key: &BuildKey, _manifest: &ArtifactManifest) -> Result<(), Error> {
        Err(Error::Unimplemented("local binary cache store"))
    }
}

#[cfg(test)]
mod tests {
    use boba_core::Version;

    use super::*;

    fn input() -> BuildKeyInput {
        BuildKeyInput {
            package: PackageId {
                name: "zlib".parse().unwrap(),
                version: Version::new(1, 0, 0),
                source: SourceId::Registry {
                    name: "main".into(),
                },
            },
            source_checksum: Digest::of(b"source"),
            abi_fingerprint: Digest::of(b"abi"),
            options: BTreeMap::new(),
            dependency_keys: Vec::new(),
        }
    }

    #[test]
    fn key_is_canonical_and_dependency_order_independent() {
        let mut input = input();
        assert_eq!(BuildKey::compute(&input), BuildKey(Digest::of(format!(
            "buildkey-v1\npackage.name=zlib\npackage.version=1.0.0\nsource.registry=main\nsource-checksum={}\nabi-fingerprint={}\n",
            input.source_checksum, input.abi_fingerprint
        ).as_bytes())));
        input.dependency_keys = vec![BuildKey(Digest::of(b"one")), BuildKey(Digest::of(b"two"))];
        let key = BuildKey::compute(&input);
        input.dependency_keys.reverse();
        assert_eq!(BuildKey::compute(&input), key);
    }

    #[test]
    fn every_input_affects_the_key() {
        let input = input();
        let key = BuildKey::compute(&input);
        let mutations: [fn(&mut BuildKeyInput); 7] = [
            |p| p.package.name = "fmt".parse().unwrap(),
            |p| p.package.version.patch += 1,
            |p| p.package.source = SourceId::Path("source".into()),
            |p| p.source_checksum = Digest::of(b"other source"),
            |p| p.abi_fingerprint = Digest::of(b"other ABI"),
            |p| {
                p.options.insert("shared".into(), "true".into());
            },
            |p| p.dependency_keys.push(BuildKey(Digest::of(b"dep"))),
        ];
        for mutate in mutations {
            let mut changed = input.clone();
            mutate(&mut changed);
            assert_ne!(key, BuildKey::compute(&changed));
        }
    }
}
