//! Defines build keys and artifact indexes over CAS blobs. Does not produce artifacts or install them.

mod local;
mod remote;
mod tree;

use std::collections::BTreeMap;

use dorn_abi::AbiProfile;
use dorn_core::{Digest, PackageId};
pub use local::{LocalBinaryCache, validate_path};
pub use remote::RemoteBinaryCache;
use serde::{Deserialize, Serialize};
pub use tree::{ArtifactLayout, validate_outputs};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("remote binary cache: {0}")]
    Remote(String),
    #[error("binary cache I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Cas(#[from] dorn_cas::Error),
    #[error("invalid cache index digest: {0}")]
    Digest(#[from] dorn_core::Error),
    #[error("invalid artifact manifest: {0}")]
    Decode(#[from] toml::de::Error),
    #[error("could not encode artifact manifest: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("unsupported artifact manifest schema {0}")]
    Schema(u32),
    #[error("invalid, duplicate, or unsupported artifact path: {0:?}")]
    ArtifactPath(std::path::PathBuf),
    #[error("invalid artifact symlink {path:?}: {reason}")]
    ArtifactSymlink {
        path: std::path::PathBuf,
        reason: &'static str,
    },
    #[error("artifact symlink copy plan exceeds {0} expanded entries")]
    CopyExpansionLimit(usize),
    #[error("binary cache key {key} already maps to {existing}, not {new}")]
    Conflict {
        key: Digest,
        existing: Digest,
        new: Digest,
    },
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BuildKey(Digest);

impl std::str::FromStr for BuildKey {
    type Err = dorn_core::Error;

    fn from_str(hex: &str) -> Result<Self, Self::Err> {
        format!("blake3:{hex}").parse().map(Self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildKeyInput {
    pub package: PackageId,
    pub source_checksum: Digest,
    pub abi_fingerprint: Digest,
    pub options: BTreeMap<String, String>,
    pub dependency_keys: Vec<BuildKey>,
}

impl BuildKey {
    pub fn hex(&self) -> String {
        self.0.hex()
    }

    pub fn compute(input: &BuildKeyInput) -> Self {
        let mut text = String::from("dorn-buildkey-v1\n");
        let mut line = |key: &str, value: &str| {
            text.push_str(key);
            text.push('=');
            text.extend(value.escape_default());
            text.push('\n');
        };
        line("package.name", &input.package.name.to_string());
        line("package.version", &input.package.version.to_string());
        line("source", &input.package.source.to_string());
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

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactManifest {
    pub non_hermetic: bool,
    pub relocation_prefixes: Vec<String>,
    pub files: Vec<ArtifactFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symlinks: Vec<ArtifactSymlink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub directories: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactSymlink {
    pub path: String,
    /// Relative target using slash separators.
    pub target: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactFile {
    /// Slash-separated relative path; the install boundary must validate it.
    pub path: String,
    pub digest: Digest,
    pub executable: bool,
    /// The install boundary must place this file in private storage before patching it.
    pub needs_relocation: bool,
}

pub trait BinaryCache {
    fn lookup(&self, key: &BuildKey) -> Result<Option<ArtifactManifest>, Error>;
    fn store(&self, key: &BuildKey, manifest: &ArtifactManifest) -> Result<(), Error>;
    fn compatible_key(
        &self,
        _input: &BuildKeyInput,
        _abi: &AbiProfile,
        _c_only: bool,
    ) -> Result<Option<BuildKey>, Error> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn capture_classifies_macho_load_paths() {
        use goblin::mach::load_command::{LC_ID_DYLIB, LC_LOAD_DYLIB, LC_RPATH};

        fn mach(paths: &[(u32, &str)]) -> Vec<u8> {
            let mut commands = Vec::new();
            for &(cmd, path) in paths {
                let offset: usize = if cmd == LC_RPATH { 12 } else { 24 };
                let size = (offset + path.len() + 1).next_multiple_of(8);
                let start = commands.len();
                for value in [cmd, size as u32, offset as u32] {
                    commands.extend_from_slice(&value.to_le_bytes());
                }
                commands.resize(start + offset, 0);
                commands.extend_from_slice(path.as_bytes());
                commands.resize(start + size, 0);
            }
            let mut image = [
                0xfeedfacf_u32,
                0x0100000c,
                0,
                6,
                paths.len() as u32,
                commands.len() as u32,
                0,
                0,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
            image.extend(commands);
            image
        }

        let temp = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(temp.path().join("cas")).unwrap();
        let stage = temp.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let clean = mach(&[
            (LC_ID_DYLIB, "@rpath/libx.dylib"),
            (LC_LOAD_DYLIB, "/usr/lib/libSystem.B.dylib"),
            (LC_RPATH, "@loader_path/../lib"),
        ]);
        let dirty = mach(&[(LC_LOAD_DYLIB, "/build/libx.dylib")]);
        for (name, image, needs_relocation) in [
            ("clean", clean.clone(), false),
            ("id", mach(&[(LC_ID_DYLIB, "/stage/libx.dylib")]), true),
            (
                "plugin-id",
                mach(&[(LC_ID_DYLIB, "/stage/plugins/libx.dylib")]),
                true,
            ),
            ("load", dirty.clone(), true),
            ("rpath", mach(&[(LC_RPATH, "/build/lib")]), true),
            (
                "system-traversal",
                mach(&[(LC_LOAD_DYLIB, "/usr/lib/../../build/libx.dylib")]),
                true,
            ),
            ("truncated", clean[..clean.len() - 1].to_vec(), true),
        ] {
            fs::write(stage.join(name), image).unwrap();
            let manifest = ArtifactManifest::capture(&cas, &stage).unwrap();
            let file = manifest
                .files
                .iter()
                .find(|file| file.path == name)
                .unwrap();
            assert_eq!(file.needs_relocation, needs_relocation, "{name}");
        }
    }

    use std::fs;

    use dorn_cas::LocalCas;
    use dorn_core::{SourceId, Version};

    use super::*;

    fn input() -> BuildKeyInput {
        BuildKeyInput {
            package: PackageId {
                name: "zlib".parse().unwrap(),
                version: Version::new(1, 0, 0),
                source: SourceId::default_registry(),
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
            "dorn-buildkey-v1\npackage.name=zlib\npackage.version=1.0.0\nsource=registry+dorn+https://index.dorn.invalid/\nsource-checksum={}\nabi-fingerprint={}\n",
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
            |p| p.package.source = SourceId::path("source").unwrap(),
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

    #[test]
    fn captures_and_publishes_canonical_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        let cache = LocalBinaryCache {
            root: dir.path().join("binary-cache"),
            cas: &cas,
        };
        let staging = dir.path().join("stage");
        fs::create_dir_all(staging.join("lib")).unwrap();
        assert!(
            ArtifactManifest::capture(&cas, &staging)
                .unwrap()
                .files
                .is_empty()
        );
        let binary = staging.join("lib/z.exe");
        fs::write(&binary, b"\x7fELFcode").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(
            staging.join("lib/a.pc"),
            format!("prefix={}", staging.display()),
        )
        .unwrap();
        fs::write(staging.join("lib/b.cmake"), "no staging prefix").unwrap();
        let mut manifest = ArtifactManifest::capture(&cas, &staging).unwrap();
        assert_eq!(
            manifest
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["lib/a.pc", "lib/b.cmake", "lib/z.exe"]
        );
        assert!(manifest.files[0].needs_relocation);
        assert!(!manifest.files[1].needs_relocation);
        assert!(manifest.files[2].needs_relocation);
        assert!(manifest.files[2].executable);
        assert_eq!(cas.read(&manifest.files[2].digest).unwrap(), b"\x7fELFcode");

        let key = BuildKey::compute(&input());
        assert_eq!(cache.lookup(&key).unwrap(), None);
        manifest.non_hermetic = true;
        let mut unsorted = manifest.clone();
        unsorted.files.reverse();
        cache.store(&key, &unsorted).unwrap();
        cache.store(&key, &manifest).unwrap();
        assert_eq!(cache.lookup(&key).unwrap(), Some(manifest.clone()));
        let hex = key.0.hex();
        let index = cache.root.join("index-v1").join(&hex[..2]).join(&hex[2..]);
        let digest: Digest = fs::read_to_string(&index).unwrap().trim().parse().unwrap();
        assert!(cas.read(&digest).unwrap().starts_with(b"schema = 1\n"));
        unsorted.files[0].executable = false;
        assert!(matches!(
            cache.store(&key, &unsorted),
            Err(Error::Conflict { .. })
        ));
        assert_eq!(cache.lookup(&key).unwrap(), Some(manifest));
    }

    #[test]
    fn missing_blobs_are_misses_but_invalid_paths_and_corruption_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        let cache = LocalBinaryCache {
            root: dir.path().join("binary-cache"),
            cas: &cas,
        };
        let key = BuildKey::compute(&input());
        let mut manifest = ArtifactManifest {
            non_hermetic: true,
            relocation_prefixes: vec![],
            files: vec![ArtifactFile {
                path: "lib/missing.a".into(),
                digest: Digest::of(b"missing"),
                executable: false,
                needs_relocation: false,
            }],
            ..ArtifactManifest::default()
        };
        cache.store(&key, &manifest).unwrap();
        assert_eq!(cache.lookup(&key).unwrap(), None);
        for path in [
            "../bad",
            "C:/bad",
            "lib\\bad",
            "/bad",
            "lib/NUL.txt",
            "lib/bad.",
        ] {
            manifest.files[0].path = path.into();
            assert!(matches!(
                cache.store(&key, &manifest),
                Err(Error::ArtifactPath(_))
            ));
        }
        let hex = key.0.hex();
        let index = cache.root.join("index-v1").join(&hex[..2]).join(&hex[2..]);
        let bogus = Digest::of(b"missing manifest");
        fs::write(&index, bogus.to_string()).unwrap();
        assert_eq!(cache.lookup(&key).unwrap(), None);
        fs::create_dir_all(cas.path(&bogus).parent().unwrap()).unwrap();
        fs::copy(
            cas.path(&cas.put_bytes(b"wrong bytes").unwrap()),
            cas.path(&bogus),
        )
        .unwrap();
        assert!(matches!(
            cache.lookup(&key),
            Err(Error::Cas(dorn_cas::Error::Corrupt { .. }))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn capture_rejects_invalid_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        let staging = dir.path().join("stage");
        fs::create_dir_all(staging.join("sub")).unwrap();
        fs::write(staging.join("file"), b"bytes").unwrap();
        std::os::unix::fs::symlink("sub", staging.join("alias")).unwrap();
        for target in [
            staging.join("file"),
            "../stage/file".into(),
            "alias/../../stage/file".into(),
            "missing/../file".into(),
            "file/".into(),
            "link".into(),
            ".".into(),
        ] {
            std::os::unix::fs::symlink(&target, staging.join("link")).unwrap();
            assert!(
                matches!(
                    ArtifactManifest::capture(&cas, &staging),
                    Err(Error::ArtifactSymlink { .. })
                ),
                "{target:?}"
            );
            fs::remove_file(staging.join("link")).unwrap();
        }
    }

    #[test]
    fn cache_validates_symlink_targets_and_stores_in_canonical_order() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        let cache = LocalBinaryCache {
            root: dir.path().join("binary"),
            cas: &cas,
        };
        let key = BuildKey::compute(&input());
        let mut manifest = ArtifactManifest {
            files: vec![ArtifactFile {
                path: "dir/file".into(),
                digest: cas.put_bytes(b"payload").unwrap(),
                executable: false,
                needs_relocation: false,
            }],
            symlinks: vec![
                ArtifactSymlink {
                    path: "alias".into(),
                    target: "dir".into(),
                },
                ArtifactSymlink {
                    path: "link".into(),
                    target: "alias/file".into(),
                },
            ],
            ..ArtifactManifest::default()
        };
        cache.store(&key, &manifest).unwrap();
        assert_eq!(cache.lookup(&key).unwrap(), Some(manifest.clone()));
        manifest.symlinks.reverse();
        cache.store(&key, &manifest).unwrap();
        manifest.symlinks[1].target = "../outside".into();
        assert!(matches!(
            cache.store(&key, &manifest),
            Err(Error::ArtifactSymlink { .. })
        ));
    }
}
