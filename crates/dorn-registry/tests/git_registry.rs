//! Git registry v1 client behavior against local `file://` copies of the signed fixture.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use dorn_cas::LocalCas;
use dorn_core::{PackageId, SourceId};
use dorn_index::{MANIFEST_PATH, Manifest, SIGNATURES_PATH, Signatures};
use dorn_registry::{Error, GitRegistry, GitRegistryConfig, GitSnapshot, Registry, verify_archive};

const IDENTITY: &str = "https://fixture.example.test/registry";
const PIN: &str = "ed25519:GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE=";
const NOW: u64 = 1_735_700_000;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../dorn-index/tests/fixtures")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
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

/// A SHA-256 Git registry whose head can be re-signed at any sequence.
struct Upstream {
    work: PathBuf,
    _dir: tempfile::TempDir,
}

impl Upstream {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("registry");
        fs::create_dir_all(&work).unwrap();
        git(
            &work,
            &["init", "--quiet", "--object-format=sha256", "-b", "main"],
        );
        copy_tree(&fixtures().join("canonical"), &work);
        Self { work, _dir: dir }
    }

    fn url(&self) -> String {
        url::Url::from_directory_path(&self.work).unwrap().into()
    }

    /// Commits the fixture re-signed at `sequence`, with an optional shard edit.
    fn publish(&self, sequence: u64, edit: impl FnOnce(&Path, &mut Manifest)) -> String {
        let path = self.work.join(MANIFEST_PATH);
        let mut manifest = Manifest::parse(&fs::read(&path).unwrap()).unwrap();
        manifest.sequence = sequence;
        edit(&self.work, &mut manifest);
        fs::write(&path, manifest.canonical_bytes().unwrap()).unwrap();
        let signatures = Signatures::sign(&manifest, &[[42; 32]]).unwrap();
        fs::write(
            self.work.join(SIGNATURES_PATH),
            signatures.canonical_bytes().unwrap(),
        )
        .unwrap();
        git(&self.work, &["add", "-A"]);
        git(
            &self.work,
            &["commit", "--quiet", "--allow-empty", "-m", "publish"],
        );
        git(&self.work, &["rev-parse", "HEAD"])
    }
}

fn source() -> SourceId {
    format!("registry+dorn+{IDENTITY}").parse().unwrap()
}

fn open(upstream: &Upstream, cache: &Path, offline: bool, pin: Option<GitSnapshot>) -> GitRegistry {
    GitRegistry::open(
        source(),
        GitRegistryConfig {
            identity: IDENTITY.into(),
            location: upstream.url(),
            reference: "refs/heads/main".into(),
            trusted_keys: vec![PIN.into()],
            minimum_sequence: 0,
        },
        cache,
        offline,
        pin,
    )
    .unwrap()
    .at_time(NOW)
}

fn id(name: &str) -> PackageId {
    PackageId {
        name: name.parse().unwrap(),
        version: "1.0.0".parse().unwrap(),
        source: source(),
    }
}

#[test]
fn syncs_incrementally_and_enforces_checkpoints() {
    let upstream = Upstream::new();
    let cache = tempfile::tempdir().unwrap();
    let first = upstream.publish(7, |_, _| {});
    let registry = open(&upstream, cache.path(), false, None);
    let wrapper = registry.versions(&"demo/wrapper".parse().unwrap()).unwrap();
    assert_eq!(wrapper.len(), 1);
    assert_eq!(wrapper[0].dependencies[0].source, source());
    assert_eq!(wrapper[0].build.backend, "cmake");
    let snapshot = registry.snapshot().unwrap();
    assert_eq!(
        (snapshot.revision.as_str(), snapshot.sequence),
        (first.as_str(), 7)
    );
    assert!(
        registry
            .versions(&"demo/absent".parse().unwrap())
            .unwrap()
            .is_empty()
    );

    // Equal sequence with identical bytes is accepted, even at a new commit.
    let same = upstream.publish(7, |_, _| {});
    assert_eq!(
        open(&upstream, cache.path(), false, None)
            .snapshot()
            .unwrap()
            .revision,
        same
    );
    // Higher sequences advance; lower or conflicting heads are rollbacks.
    let newer = upstream.publish(9, |_, _| {});
    assert_eq!(
        open(&upstream, cache.path(), false, None)
            .snapshot()
            .unwrap()
            .revision,
        newer
    );
    upstream.publish(8, |_, _| {});
    let error = open(&upstream, cache.path(), false, None)
        .snapshot()
        .unwrap_err();
    assert!(
        matches!(error, Error::Signature(ref message) if message.contains("sequence")),
        "{error}"
    );
    upstream.publish(9, |_, manifest| manifest.expires_at += 1);
    assert!(matches!(
        open(&upstream, cache.path(), false, None).snapshot(),
        Err(Error::Signature(_))
    ));

    // Offline reuses the cached head, and a locked commit replays after the head moved.
    let offline = open(&upstream, cache.path(), true, None);
    assert_eq!(offline.snapshot().unwrap().revision, newer);
    let pinned = open(&upstream, cache.path(), true, Some(snapshot.clone()));
    assert_eq!(
        pinned
            .versions(&"demo/base".parse().unwrap())
            .unwrap()
            .len(),
        1
    );
    let fresh = tempfile::tempdir().unwrap();
    let replayed = open(&upstream, fresh.path(), false, Some(snapshot.clone()));
    assert_eq!(replayed.snapshot().unwrap(), snapshot);
    let wrong = GitSnapshot {
        sequence: 9,
        ..snapshot
    };
    assert!(matches!(
        open(&upstream, cache.path(), true, Some(wrong)).snapshot(),
        Err(Error::Signature(_))
    ));
}

#[test]
fn rejects_untrusted_stale_and_tampered_heads() {
    let upstream = Upstream::new();
    upstream.publish(7, |_, _| {});
    let cache = tempfile::tempdir().unwrap();
    let stale = open(&upstream, cache.path(), false, None).at_time(1_800_000_000);
    assert!(matches!(stale.snapshot(), Err(Error::Signature(m)) if m.contains("expired")));

    let mut config = GitRegistryConfig {
        identity: IDENTITY.into(),
        location: upstream.url(),
        reference: "refs/heads/main".into(),
        trusted_keys: vec!["ed25519:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into()],
        minimum_sequence: 0,
    };
    let untrusted = GitRegistry::open(source(), config.clone(), cache.path(), false, None)
        .unwrap()
        .at_time(NOW);
    assert!(matches!(untrusted.snapshot(), Err(Error::Signature(_))));
    config.trusted_keys = vec![PIN.into()];
    config.minimum_sequence = 8;
    let floor = GitRegistry::open(source(), config.clone(), cache.path(), false, None)
        .unwrap()
        .at_time(NOW);
    assert!(matches!(floor.snapshot(), Err(Error::Signature(_))));

    // A snapshot accepted under one project's keys never replays under another's.
    let pin = open(&upstream, cache.path(), false, None)
        .snapshot()
        .unwrap();
    config.minimum_sequence = 0;
    config.trusted_keys = vec!["ed25519:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into()];
    let replayed = GitRegistry::open(source(), config, cache.path(), true, Some(pin))
        .unwrap()
        .at_time(NOW);
    assert!(matches!(replayed.snapshot(), Err(Error::Signature(_))));

    // A shard edited after signing fails its manifest digest on first read.
    let shard = upstream.work.join(dorn_index::package_index_path(
        &"demo/base".parse().unwrap(),
    ));
    let text = fs::read_to_string(&shard).unwrap().replace("MIT", "BSD");
    fs::write(&shard, text).unwrap();
    upstream.publish(10, |_, _| {});
    let tampered = open(&upstream, cache.path(), false, None);
    assert!(tampered.versions(&"demo/wrapper".parse().unwrap()).is_ok());
    assert!(matches!(
        tampered.versions(&"demo/base".parse().unwrap()),
        Err(Error::Signature(_))
    ));
}

#[test]
fn verifies_archives_and_sidecars_lazily() {
    let upstream = Upstream::new();
    upstream.publish(7, |_, _| {});
    let cache = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(cache.path().join("cas")).unwrap();
    let registry = open(&upstream, cache.path(), true, None);
    assert!(matches!(registry.snapshot(), Err(Error::Offline(_))));

    let registry = open(&upstream, cache.path(), false, None);
    let base = id("demo/base");
    let release = registry.release(&base).unwrap();
    let archive = fs::read(fixtures().join("sources/example.tar")).unwrap();
    verify_archive(archive.as_slice(), &release.source).unwrap();
    let mut wrong = release.source.clone();
    wrong.sha256 = Some("0".repeat(64));
    assert!(
        matches!(verify_archive(archive.as_slice(), &wrong), Err(Error::Index(m)) if m.contains("SHA-256"))
    );
    let wrapper = registry.release(&id("demo/wrapper")).unwrap();
    let mut wrong = wrapper.source.clone();
    wrong.sha512 = Some("0".repeat(128));
    assert!(
        matches!(verify_archive(archive.as_slice(), &wrong), Err(Error::Index(m)) if m.contains("SHA-512"))
    );

    // Locking reads metadata only; offline acquisition needs a verified CAS hit.
    let offline = open(
        &upstream,
        cache.path(),
        true,
        Some(registry.snapshot().unwrap()),
    );
    let digest = release.source.blake3;
    assert!(matches!(
        offline.fetch_source(&base, &digest, &cas),
        Err(Error::Offline(_))
    ));
    cas.put_bytes(&archive).unwrap();
    assert_eq!(offline.fetch_source(&base, &digest, &cas).unwrap(), digest);
    assert!(matches!(
        offline.fetch_source(&base, &dorn_core::Digest::of(b"other"), &cas),
        Err(Error::Checksum { .. })
    ));
    let summary = offline.package(&base).unwrap();
    assert!(summary.build.options["dorn.git-sidecars"].starts_with("strip="));
    assert!(
        offline
            .locked(&base, &digest, summary.sha256.as_deref(), None)
            .is_err()
    );
    offline
        .locked(
            &base,
            &digest,
            summary.sha256.as_deref(),
            summary.download_url.as_deref(),
        )
        .unwrap();

    let (recipe, patches) = offline.sidecars(&base).unwrap();
    assert!(recipe.unwrap().starts_with(b"[package]") || !patches.is_empty());
    assert_eq!(patches.len(), release.build.patches.len());
    assert_eq!(
        offline.sidecars(&id("demo/wrapper")).unwrap(),
        (None, Vec::new())
    );
}

#[test]
fn rejects_oversized_metadata() {
    let upstream = Upstream::new();
    upstream.publish(7, |work, _| {
        let shard = work.join(dorn_index::package_index_path(
            &"demo/base".parse().unwrap(),
        ));
        fs::write(shard, vec![b' '; (64 << 20) + 1]).unwrap();
    });
    let cache = tempfile::tempdir().unwrap();
    let registry = open(&upstream, cache.path(), false, None);
    let name = "demo/base".parse().unwrap();
    assert!(matches!(registry.versions(&name), Err(Error::Git(m)) if m.contains("exceeds")));
}
