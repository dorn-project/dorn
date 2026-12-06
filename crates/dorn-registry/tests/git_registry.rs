//! Git registry v1 client behavior against local `file://` copies of the fixture.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageName, SourceId};
use dorn_index::{MANIFEST_PATH, Manifest, PackageIndex, package_index_path};
use dorn_registry::{Error, GitRegistry, GitRegistryConfig, GitSnapshot, Registry, verify_archive};

const IDENTITY: &str = "https://fixture.example.test/registry";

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

/// A SHA-256 Git registry that can publish successive commits.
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

    /// Commits the fixture with an optional shard edit.
    fn publish(&self, edit: impl FnOnce(&Path, &mut Manifest)) -> String {
        let path = self.work.join(MANIFEST_PATH);
        let mut manifest = Manifest::parse(&fs::read(&path).unwrap()).unwrap();
        edit(&self.work, &mut manifest);
        fs::write(&path, manifest.canonical_bytes().unwrap()).unwrap();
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
        },
        cache,
        offline,
        pin,
    )
    .unwrap()
}

fn id(name: &str) -> PackageId {
    PackageId {
        name: name.parse().unwrap(),
        version: "1.0.0".parse().unwrap(),
        source: source(),
    }
}

#[test]
fn accepts_only_authenticated_or_local_transports() {
    let cache = tempfile::tempdir().unwrap();
    let open = |location: &str| {
        GitRegistry::open(
            source(),
            GitRegistryConfig {
                identity: IDENTITY.into(),
                location: location.into(),
                reference: "refs/heads/main".into(),
            },
            cache.path(),
            false,
            None,
        )
    };
    for scheme in ["http", "git"] {
        assert!(matches!(
            open(&format!("{scheme}://example.test/registry")),
            Err(Error::Index(message)) if message.contains("use HTTPS, SSH, or a local file")
        ));
    }
    for scheme in ["https", "ssh"] {
        assert!(open(&format!("{scheme}://example.test/registry")).is_ok());
    }
    assert!(open(&Upstream::new().url()).is_ok());
}

#[test]
fn build_subdirectory_changes_the_sidecars_key() {
    let upstream = Upstream::new();
    let cache = tempfile::tempdir().unwrap();
    let name = "demo/base".parse().unwrap();
    let key = || {
        open(&upstream, cache.path(), false, None)
            .versions(&name)
            .unwrap()[0]
            .build
            .options["dorn.git-sidecars"]
            .clone()
    };
    upstream.publish(|_, _| {});
    let root_key = key();
    upstream.publish(|work, manifest| {
        let path = work.join(package_index_path(&name));
        let mut shard: PackageIndex = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        shard.versions[0].build.source_subdir = Some("build/cmake".into());
        let bytes = shard.canonical_bytes().unwrap();
        manifest.packages.insert(name.clone(), Digest::of(&bytes));
        fs::write(path, bytes).unwrap();
    });
    assert_eq!(key(), format!("{root_key};source_subdir=build/cmake"));
}

#[test]
fn offline_heads_are_isolated_by_origin() {
    let first = Upstream::new();
    let second = Upstream::new();
    let cache = tempfile::tempdir().unwrap();
    first.publish(|_, _| {});
    second.publish(|_, manifest| manifest.packages.clear());
    let snapshot = open(&first, cache.path(), false, None).snapshot().unwrap();
    assert_eq!(
        open(&first, cache.path(), true, None).snapshot().unwrap(),
        snapshot
    );
    assert!(matches!(
        open(&second, cache.path(), true, None).snapshot(),
        Err(Error::Offline(_))
    ));
    let second_snapshot = open(&second, cache.path(), false, None).snapshot().unwrap();
    assert_ne!(second_snapshot, snapshot);
    assert_eq!(
        open(&first, cache.path(), true, None).snapshot().unwrap(),
        snapshot
    );
}

#[test]
fn replays_cached_pins_offline_after_switching_mirrors() {
    let first = Upstream::new();
    let second = Upstream::new();
    let cache = tempfile::tempdir().unwrap();
    first.publish(|_, _| {});
    let original = open(&first, cache.path(), false, None);
    let package = id("demo/base");
    let sidecars = original.sidecars(&package).unwrap();
    let pin = original.snapshot().unwrap();
    let migrated = open(&second, cache.path(), true, Some(pin.clone()));
    assert_eq!(migrated.snapshot().unwrap(), pin);
    assert_eq!(migrated.sidecars(&package).unwrap(), sidecars);
    assert!(matches!(
        open(&second, cache.path(), true, None).snapshot(),
        Err(Error::Offline(_))
    ));
    let wrong = GitSnapshot {
        manifest: Digest::of(b"wrong manifest"),
        ..pin
    };
    assert!(matches!(
        open(&second, cache.path(), true, Some(wrong)).snapshot(),
        Err(Error::Index(_))
    ));
}

#[test]
fn syncs_incrementally_and_pins_exact_commits() {
    let upstream = Upstream::new();
    let cache = tempfile::tempdir().unwrap();
    let first = upstream.publish(|_, _| {});
    let registry = open(&upstream, cache.path(), false, None);
    let wrapper = registry.versions(&"demo/wrapper".parse().unwrap()).unwrap();
    assert_eq!(wrapper.len(), 1);
    assert_eq!(wrapper[0].dependencies[0].source, source());
    assert_eq!(wrapper[0].build.backend, "cmake");
    let snapshot = registry.snapshot().unwrap();
    assert_eq!(snapshot.revision, first);
    assert!(
        registry
            .versions(&"demo/absent".parse().unwrap())
            .unwrap()
            .is_empty()
    );

    let newer = upstream.publish(|_, _| {});
    assert_eq!(
        open(&upstream, cache.path(), false, None)
            .snapshot()
            .unwrap()
            .revision,
        newer
    );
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
        manifest: dorn_core::Digest::of(b"wrong manifest"),
        ..snapshot
    };
    assert!(matches!(
        open(&upstream, cache.path(), true, Some(wrong)).snapshot(),
        Err(Error::Index(_))
    ));
}

#[test]
fn rejects_wrong_identity_and_tampered_shards() {
    let upstream = Upstream::new();
    upstream.publish(|_, manifest| manifest.registry = "https://wrong.example.test".into());
    let cache = tempfile::tempdir().unwrap();
    assert!(
        matches!(open(&upstream, cache.path(), false, None).snapshot(), Err(Error::Index(message)) if message.contains("identity"))
    );

    let shard = upstream.work.join(dorn_index::package_index_path(
        &"demo/base".parse().unwrap(),
    ));
    let text = fs::read_to_string(&shard).unwrap().replace("MIT", "BSD");
    fs::write(&shard, text).unwrap();
    upstream.publish(|_, manifest| manifest.registry = IDENTITY.into());
    let tampered = open(&upstream, cache.path(), false, None);
    assert!(tampered.versions(&"demo/wrapper".parse().unwrap()).is_ok());
    assert!(matches!(
        tampered.versions(&"demo/base".parse().unwrap()),
        Err(Error::Index(message)) if message.contains("digest")
    ));
}

#[test]
fn verifies_archives_and_sidecars_lazily() {
    let upstream = Upstream::new();
    upstream.publish(|_, _| {});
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
    upstream.publish(|work, _| {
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

fn promisor_packs(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| match path.is_dir() {
            true => promisor_packs(&path),
            false => usize::from(path.extension().is_some_and(|ext| ext == "promisor")),
        })
        .sum()
}

#[test]
fn prefetches_a_dependency_wave_in_one_fetch() {
    let upstream = Upstream::new();
    // A filtering server, so shard reads really are lazy fetches from a blobless clone.
    git(
        &upstream.work,
        &["config", "uploadpack.allowFilter", "true"],
    );
    git(
        &upstream.work,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    upstream.publish(|_, _| {});
    let names: [PackageName; 2] = [
        "demo/base".parse().unwrap(),
        "demo/wrapper".parse().unwrap(),
    ];

    // Without a prefetch, every shard costs its own fetch.
    let lazy = tempfile::tempdir().unwrap();
    let registry = open(&upstream, lazy.path(), false, None);
    registry.snapshot().unwrap();
    let head = promisor_packs(lazy.path());
    for name in &names {
        registry.versions(name).unwrap();
    }
    assert_eq!(promisor_packs(lazy.path()), head + 2);

    let cache = tempfile::tempdir().unwrap();
    let registry = open(&upstream, cache.path(), false, None);
    registry.prefetch(names.clone());
    assert_eq!(promisor_packs(cache.path()), head + 1);
    for name in &names {
        assert_eq!(registry.versions(name).unwrap().len(), 1);
    }
    assert_eq!(promisor_packs(cache.path()), head + 1);
    // The fetched shards are cached for offline use at the same revision.
    let offline = open(&upstream, cache.path(), true, None);
    for name in &names {
        assert_eq!(offline.versions(name).unwrap().len(), 1);
    }
    assert_eq!(offline.snapshot().unwrap(), registry.snapshot().unwrap());
}
