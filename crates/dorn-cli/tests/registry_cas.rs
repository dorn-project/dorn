use std::collections::BTreeMap;

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageSummary, SourceId, Version};
use dorn_registry::{Error, MemoryRegistry, Registry};

#[test]
fn memory_registry_fetch_uses_full_identity_and_stores_verified_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(temp.path()).unwrap();
    let mut registry = MemoryRegistry::new("fixtures");
    let id = PackageId {
        name: "zlib".parse().unwrap(),
        version: Version::new(1, 0, 0),
        source: SourceId::default_registry(),
    };
    let bytes = b"source archive";
    let checksum = Digest::of(bytes);
    assert!(matches!(
        registry.fetch_source(&id, &checksum, &cas),
        Err(Error::MissingSource(_))
    ));
    registry
        .add(
            PackageSummary {
                id: id.clone(),
                checksum,
                sha256: None,
                download_url: None,
                dependencies: Vec::new(),
                features: BTreeMap::new(),
                build: Default::default(),
                language: None,
            },
            bytes.to_vec(),
        )
        .unwrap();
    assert_eq!(
        registry.fetch_source(&id, &checksum, &cas).unwrap(),
        checksum
    );
    assert_eq!(cas.read(&checksum).unwrap(), bytes);
    let mut wrong_source = id;
    wrong_source.source = SourceId::path("local").unwrap();
    assert!(matches!(
        registry.fetch_source(&wrong_source, &checksum, &cas),
        Err(Error::MissingSource(_))
    ));
}

mod git_registry {
    use std::{fs, path::Path, process::Command as Git};

    use assert_cmd::Command;
    use dorn_cas::LocalCas;
    use dorn_index::{MANIFEST_PATH, Manifest, SIGNATURES_PATH, Signatures};
    use dorn_lockfile::Lockfile;
    use predicates::prelude::*;

    const PIN: &str = "ed25519:GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE=";

    fn fixtures() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../dorn-index/tests/fixtures")
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Git::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn copy_tree(from: &Path, to: &Path) {
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                fs::create_dir_all(&target).unwrap();
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// Re-signs the fixture with a window around the real clock, as `dorn` uses system time.
    fn publish(work: &Path, sequence: u64) -> String {
        let path = work.join(MANIFEST_PATH);
        let mut manifest = Manifest::parse(&fs::read(&path).unwrap()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        (manifest.sequence, manifest.issued_at, manifest.expires_at) =
            (sequence, now - 60, now + 3600);
        fs::write(&path, manifest.canonical_bytes().unwrap()).unwrap();
        let signatures = Signatures::sign(&manifest, &[[42; 32]]).unwrap();
        fs::write(
            work.join(SIGNATURES_PATH),
            signatures.canonical_bytes().unwrap(),
        )
        .unwrap();
        git(work, &["add", "-A"]);
        git(work, &["commit", "--quiet", "-m", "publish"]);
        git(work, &["rev-parse", "HEAD"])
    }

    #[test]
    fn default_git_registry_locks_metadata_only_and_replays_offline() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let work = path.join("upstream");
        fs::create_dir_all(&work).unwrap();
        git(
            &work,
            &["init", "--quiet", "--object-format=sha256", "-b", "main"],
        );
        copy_tree(&fixtures().join("canonical"), &work);
        let first = publish(&work, 7);
        fs::write(
            path.join("dorn.toml"),
            format!(
                r#"[package]
name = "consumer"
version = "1.0.0"
targets = ["x86_64-linux-gnu"]
[registries.default]
protocol = "git"
url = "https://fixture.example.test/registry"
index = "{index}"
trusted-keys = ["{PIN}"]
[dependencies]
"demo/wrapper" = "1"
"#,
                index = url::Url::from_directory_path(&work).unwrap()
            ),
        )
        .unwrap();
        let dorn = |args: &[&str]| {
            let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
            command
                .current_dir(path)
                .args(["--cache-dir", "cache"])
                .args(args);
            command
        };
        dorn(&["lock"]).assert().success();
        let text = fs::read_to_string(path.join("dorn.lock")).unwrap();
        let lock = Lockfile::from_str(&text).unwrap();
        assert_eq!(lock.version, dorn_lockfile::FORMAT_VERSION);
        assert_eq!(lock.registries.len(), 1, "{text}");
        assert_eq!(
            (
                lock.registries[0].revision.as_str(),
                lock.registries[0].sequence
            ),
            (first.as_str(), 7)
        );
        let names: Vec<_> = lock.packages.iter().map(|p| p.name.to_string()).collect();
        assert!(names.contains(&"demo/base".into()), "{text}");
        let wrapper = lock
            .packages
            .iter()
            .find(|p| p.name.to_string() == "demo/wrapper")
            .unwrap();
        assert_eq!(wrapper.sha512.as_ref().map(String::len), Some(128));
        assert_eq!(wrapper.provenance.as_ref().unwrap().ecosystem, "vcpkg");
        // Locking is metadata-only: no archive was downloaded into the CAS.
        let cas = LocalCas::open(path.join("cache/cas")).unwrap();
        assert!(!cas.contains(&wrapper.checksum.unwrap()));

        // A newer signed head does not move an existing lock; offline replay reproduces it.
        publish(&work, 8);
        dorn(&["lock"]).assert().success();
        assert_eq!(fs::read_to_string(path.join("dorn.lock")).unwrap(), text);
        dorn(&["--offline", "lock", "--locked"]).assert().success();

        dorn(&["--offline", "fetch", "--target", "x86_64-linux-gnu"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("offline"));
        cas.put_bytes(&fs::read(fixtures().join("sources/example.tar")).unwrap())
            .unwrap();
        dorn(&["--offline", "fetch", "--target", "x86_64-linux-gnu"])
            .assert()
            .success();
        dorn(&["--offline", "sbom", "--target", "x86_64-linux-gnu"])
            .assert()
            .success()
            .stdout(predicate::str::contains("SHA-512"))
            .stdout(predicate::str::contains("MIT OR Apache-2.0"));

        // Deleting the lock relocks from the latest signed head.
        fs::remove_file(path.join("dorn.lock")).unwrap();
        dorn(&["lock"]).assert().success();
        let relocked =
            Lockfile::from_str(&fs::read_to_string(path.join("dorn.lock")).unwrap()).unwrap();
        assert_eq!(relocked.registries[0].sequence, 8);
    }
}
