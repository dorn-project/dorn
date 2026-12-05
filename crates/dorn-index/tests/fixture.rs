use std::{fs, path::Path};

use dorn_core::{Digest, PackageName};
use dorn_index::{
    Backend, ConversionStatus, Error, GitOid, MANIFEST_PATH, Manifest, PackageIndex,
    SIGNATURES_PATH, Signatures, package_index_path, release_dir, verify_blob,
};
use sha2::{Digest as _, Sha256, Sha512};

const MANIFEST: &[u8] = include_bytes!("fixtures/canonical/git-index/v1/manifest.json");
const SIGNATURES: &[u8] = include_bytes!("fixtures/canonical/git-index/v1/manifest.sig.json");
const ARCHIVE: &[u8] = include_bytes!("fixtures/sources/example.tar");

fn pin() -> String {
    include_str!("fixtures/TEST-KEY.txt")
        .lines()
        .find_map(|line| line.strip_prefix("pin: "))
        .unwrap()
        .into()
}

#[test]
fn source_subdir_is_optional_and_uses_relative_path_components() {
    let original = include_bytes!("fixtures/canonical/git-index/v1/packages/demo/wrapper.json");
    let mut shard = PackageIndex::parse(original).unwrap();
    assert_eq!(shard.versions[0].build.source_subdir, None);
    assert_eq!(shard.canonical_bytes().unwrap(), original);

    shard.versions[0].build.source_subdir = Some("build/cmake".into());
    let encoded = shard.canonical_bytes().unwrap();
    assert_eq!(PackageIndex::parse(&encoded).unwrap(), shard);

    let encoded = std::str::from_utf8(&encoded).unwrap();
    for invalid in [
        "",
        ".",
        "..",
        "build/./cmake",
        "build/../cmake",
        "/build",
        "build/",
        "build//cmake",
        "C:build",
        "C:/build",
        r"C:\build",
        r"build\cmake",
        "build\0cmake",
    ] {
        let invalid = serde_json::to_string(invalid).unwrap();
        let bytes = encoded.replace("\"build/cmake\"", &invalid);
        assert!(
            matches!(
                PackageIndex::parse(bytes.as_bytes()),
                Err(Error::Invalid("build source_subdir"))
            ),
            "{invalid}"
        );
    }
}

#[test]
fn canonical_fixture_authenticates_every_blob() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let signatures = Signatures::parse(SIGNATURES).unwrap();
    signatures
        .verify(&manifest, &manifest.registry, &[pin()])
        .unwrap();
    assert_eq!(manifest.canonical_bytes().unwrap(), MANIFEST);
    assert_eq!(signatures.canonical_bytes().unwrap(), SIGNATURES);
    assert_eq!(
        Signatures::sign(&manifest, &[[42; 32]]).unwrap(),
        signatures
    );
    assert_eq!(
        manifest.digest().unwrap().to_string(),
        "blake3:6ebc886dd948b0fda04f7675b03e6bec6fc6e11a13cfff260ad39dc3416b3e53"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/canonical");
    assert_eq!(fs::read(root.join(MANIFEST_PATH)).unwrap(), MANIFEST);
    assert_eq!(fs::read(root.join(SIGNATURES_PATH)).unwrap(), SIGNATURES);
    assert_eq!(manifest.packages.len(), 2);
    for (name, digest) in &manifest.packages {
        let bytes = fs::read(root.join(package_index_path(name))).unwrap();
        let shard = manifest.verify_package(name, &bytes).unwrap();
        assert_eq!(shard.canonical_bytes().unwrap(), bytes);
        assert_eq!(&shard.digest().unwrap(), digest);
        for release in shard.versions {
            let directory = root.join(release_dir(name, &release.version));
            verify_blob(ARCHIVE, &release.source.blake3).unwrap();
            if let Some(pin) = &release.source.sha256 {
                assert_eq!(*pin, format!("{:x}", Sha256::digest(ARCHIVE)));
            }
            if let Some(pin) = &release.source.sha512 {
                assert_eq!(*pin, format!("{:x}", Sha512::digest(ARCHIVE)));
            }
            if release.build.backend == Backend::Recipe {
                let recipe = fs::read(directory.join("recipe.toml")).unwrap();
                release.verify_recipe(name, &recipe).unwrap();
                assert!(matches!(
                    release.verify_recipe(&"other".parse().unwrap(), &recipe),
                    Err(Error::Invalid(_))
                ));
            }
            for (i, digest) in release.build.patches.iter().enumerate() {
                let patch =
                    fs::read(directory.join(format!("patches/{:04}.patch", i + 1))).unwrap();
                verify_blob(&patch, digest).unwrap();
                assert!(matches!(
                    verify_blob(b"changed", digest),
                    Err(Error::DigestMismatch)
                ));
            }
        }
    }
}

#[test]
fn rejects_noncanonical_and_mismatched_metadata() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    assert!(matches!(
        Manifest::parse(&MANIFEST[..MANIFEST.len() - 1]),
        Err(Error::NonCanonical)
    ));
    let repeated =
        String::from_utf8_lossy(MANIFEST).replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1);
    assert!(Manifest::parse(repeated.as_bytes()).is_err());
    let future = String::from_utf8_lossy(MANIFEST).replacen("\"schema\":1", "\"schema\":99", 1);
    assert!(matches!(
        Manifest::parse(future.as_bytes()),
        Err(Error::UnsupportedVersion(99))
    ));
    let name: PackageName = "demo/wrapper".parse().unwrap();
    let bytes = include_bytes!("fixtures/canonical/git-index/v1/packages/demo/wrapper.json");
    let mut shard = PackageIndex::parse(bytes).unwrap();
    assert!(matches!(
        manifest.verify_package(&name, b"unexpected"),
        Err(Error::DigestMismatch)
    ));
    shard.name = "other".parse().unwrap();
    manifest
        .packages
        .insert(name.clone(), shard.digest().unwrap());
    assert!(matches!(
        manifest.verify_package(&name, &shard.canonical_bytes().unwrap()),
        Err(Error::PackageMismatch)
    ));
    let release = &mut shard.versions[0];
    release.provenance.status = ConversionStatus::Native;
    assert!(matches!(release.validate(), Err(Error::Invalid(_))));
    release.provenance.status = ConversionStatus::Verified;
    release.source.sha512 = None;
    assert!(matches!(release.validate(), Err(Error::Invalid(_))));
}

#[test]
fn authentication_and_head_policy_are_independent() {
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    let signatures = Signatures::parse(SIGNATURES).unwrap();
    let revision: GitOid = "a".repeat(64).parse().unwrap();
    let mirror_revision: GitOid = "b".repeat(64).parse().unwrap();
    let next: GitOid = "c".repeat(64).parse().unwrap();
    assert!("a".repeat(40).parse::<GitOid>().is_err());
    assert!("A".repeat(64).parse::<GitOid>().is_err());
    assert!("0".repeat(64).parse::<GitOid>().is_err());
    let when = manifest.issued_at;
    assert!(matches!(
        signatures.verify(&manifest, &manifest.registry, &[]),
        Err(Error::TrustRoot)
    ));
    assert!(matches!(
        signatures.verify(&manifest, &manifest.registry, &[pin(), "bogus-key".into()]),
        Err(Error::TrustRoot)
    ));
    assert!(matches!(
        signatures.verify(&manifest, "https://wrong.example.test", &[pin()]),
        Err(Error::RegistryIdentity)
    ));
    let overlap = Signatures::sign(&manifest, &[[42; 32], [43; 32]]).unwrap();
    overlap
        .verify(&manifest, &manifest.registry, &[pin()])
        .unwrap();
    assert!(matches!(
        manifest.check_head(&revision, manifest.expires_at, 0, None),
        Err(Error::Freshness)
    ));
    assert!(matches!(
        manifest.check_head(&revision, when, manifest.sequence + 1, None),
        Err(Error::Rollback)
    ));
    let old = manifest.check_head(&revision, when, 0, None).unwrap();
    assert_eq!(
        manifest.check_head(&revision, when, 0, Some(&old)).unwrap(),
        old
    );
    let mirrored = manifest
        .check_head(&mirror_revision, when, 0, Some(&old))
        .unwrap();
    assert_eq!(mirrored.revision, mirror_revision);
    assert_eq!(mirrored.sequence, old.sequence);
    assert_eq!(mirrored.manifest, old.manifest);
    let mut conflicting = manifest.clone();
    conflicting.expires_at += 1;
    assert!(matches!(
        conflicting.check_head(&next, when, 0, Some(&old)),
        Err(Error::Rollback)
    ));
    manifest.sequence -= 1;
    assert!(matches!(
        manifest.check_head(&next, when, 0, Some(&old)),
        Err(Error::Rollback)
    ));
    manifest.sequence += 2;
    assert!(matches!(
        signatures.verify(&manifest, &manifest.registry, &[pin()]),
        Err(Error::Signature)
    ));
    Signatures::sign(&manifest, &[[42; 32]])
        .unwrap()
        .verify(&manifest, &manifest.registry, &[pin()])
        .unwrap();
    // A fresh signed update needs no relationship to the last mirror's commit.
    let updated = manifest
        .check_head(&next, when, 0, Some(&mirrored))
        .unwrap();
    assert_eq!(updated.revision, next);
    assert_eq!(updated.sequence, old.sequence + 1);
    assert_eq!(
        manifest
            .check_head(&revision, when, 0, Some(&old))
            .unwrap()
            .sequence,
        old.sequence + 1
    );
    assert_ne!(old.manifest, Digest::of(b"changed"));
}
