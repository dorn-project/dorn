use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use sha2::Digest as _;

use super::*;

/// Toy index: `ports/<port>` lines are `<version> <url> <sha256>` or `<version> !<reason>`.
struct Lines;

impl ForeignIndex for Lines {
    fn releases(
        &self,
        port: &str,
        _source: &SourceId,
        read: &ReadFile<'_>,
    ) -> Result<Vec<(String, Result<ForeignRelease, String>)>, Error> {
        let Some(text) = read(&format!("ports/{port}"))? else {
            return Ok(Vec::new());
        };
        Ok(text
            .lines()
            .map(|line| {
                let (version, rest) = line.split_once(' ').unwrap();
                let release = match rest.strip_prefix('!') {
                    Some(reason) => Err(reason.to_owned()),
                    None => {
                        let (url, sha) = rest.split_once(' ').unwrap();
                        Ok(ForeignRelease {
                            version: version.parse().unwrap(),
                            url: url.into(),
                            pin: ForeignPin::Sha256(sha.into()),
                            dependencies: Vec::new(),
                            build: PackageBuild::default(),
                        })
                    }
                };
                (version.to_owned(), release)
            })
            .collect())
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Serves fixed paths until the test ends; counts requests.
fn serve(files: BTreeMap<String, Vec<u8>>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            counter.fetch_add(1, Ordering::SeqCst);
            let mut lines = BufReader::new(&mut stream).lines();
            let request = lines.next().unwrap().unwrap();
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let path = request.split(' ').nth(1).unwrap().trim_start_matches('/');
            let (status, body) = match files.get(path) {
                Some(body) => ("200 OK", body.as_slice()),
                None => ("404 Not Found", &b""[..]),
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        }
    });
    (base, count)
}

fn conan() -> SourceId {
    "registry+conan+https://center.example/".parse().unwrap()
}

#[test]
fn lists_verified_upstream_archives_over_http_and_offline() {
    let archive = b"upstream archive".to_vec();
    let ports = format!(
        "1.0.0 @a.tar.gz {}\n2.0.0 !Conan patches need a reviewed overlay",
        sha256(&archive)
    );
    let (base, requests) = serve(BTreeMap::from([
        ("ports/demo".into(), ports.into_bytes()),
        (
            "ports/bad".into(),
            format!("1.0.0 @a.tar.gz {}", sha256(b"other")).into_bytes(),
        ),
        ("ports/broken".into(), b"1.0.0 !no static source".to_vec()),
        ("a.tar.gz".into(), archive.clone()),
    ]));
    /// Expands `@` to the loopback base URL.
    struct Rebased(String);
    impl ForeignIndex for Rebased {
        fn releases(
            &self,
            port: &str,
            source: &SourceId,
            read: &ReadFile<'_>,
        ) -> Result<Vec<(String, Result<ForeignRelease, String>)>, Error> {
            Lines.releases(port, source, &|path| {
                Ok(read(path)?.map(|text| text.replace('@', &self.0)))
            })
        }
    }
    let cache = tempfile::tempdir().unwrap();
    let open = |offline| {
        ForeignRegistry::new(
            conan(),
            &base,
            cache.path(),
            offline,
            None,
            Box::new(Rebased(base.clone())),
            false,
        )
        .unwrap()
    };
    let online = open(false);
    let name: PackageName = "conan/demo".parse().unwrap();
    let packages = online.versions(&name).unwrap();
    assert_eq!(packages.len(), 1);
    assert_ne!(packages[0].checksum, Digest::of(&archive));
    assert_eq!(packages[0].id.source, conan());
    assert_eq!(
        packages[0].sha256.as_deref(),
        Some(sha256(&archive).as_str())
    );
    // Listings read metadata only; archives are downloaded for selected packages.
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let package = online.package(&packages[0].id).unwrap();
    assert_eq!(package.checksum, Digest::of(&archive));
    // Only the archive: `package` reuses the listed metadata.
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    let fresh = tempfile::tempdir().unwrap();
    let locked = ForeignRegistry::new(
        conan(),
        &base,
        fresh.path(),
        false,
        None,
        Box::new(Rebased(base.clone())),
        false,
    )
    .unwrap();
    let pins = |sha256: Option<&str>, url: Option<&str>| {
        locked.locked(&package.id, &package.checksum, sha256, url)
    };
    let url = package.download_url.as_deref();
    assert_eq!(pins(package.sha256.as_deref(), url).unwrap(), package);
    // The lock recorded another upstream pin or URL: relock instead of pairing them.
    assert!(matches!(pins(Some("00"), url), Err(Error::Relock(_))));
    assert!(matches!(
        pins(
            package.sha256.as_deref(),
            Some("https://moved.example/a.tar.gz")
        ),
        Err(Error::Relock(_))
    ));
    // Metadata only: a locked summary never downloads the archive.
    assert_eq!(requests.load(Ordering::SeqCst), 3);
    let bad = online.versions(&"conan/bad".parse().unwrap()).unwrap();
    let error = online.package(&bad[0].id).unwrap_err();
    assert!(error.to_string().contains("SHA-256 mismatch"), "{error}");
    let broken = "conan/broken".parse().unwrap();
    assert!(online.versions(&broken).unwrap().is_empty());
    let unsupported = online.unsupported(&broken).unwrap().join("\n");
    assert!(
        unsupported.contains("1.0.0: no static source"),
        "{unsupported}"
    );
    assert_eq!(
        online.unsupported(&name).unwrap(),
        ["conan/demo 2.0.0: Conan patches need a reviewed overlay"]
    );
    assert!(
        online
            .versions(&"conan/missing".parse().unwrap())
            .unwrap()
            .is_empty()
    );
    assert!(
        online
            .versions(&"vcpkg/demo".parse().unwrap())
            .unwrap()
            .is_empty()
    );

    let before = requests.load(Ordering::SeqCst);
    let offline = open(true);
    assert_eq!(offline.versions(&name).unwrap(), packages);
    assert_eq!(offline.package(&package.id).unwrap(), package);
    let cas_dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(cas_dir.path()).unwrap();
    assert!(matches!(
        offline.fetch_source(&package.id, &packages[0].checksum, &cas),
        Err(Error::Checksum { .. })
    ));
    offline
        .fetch_source(&package.id, &package.checksum, &cas)
        .unwrap();
    cas.verify(&package.checksum).unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), before);
    let mut missing = package.id.clone();
    missing.version = "9.0.0".parse().unwrap();
    assert!(matches!(
        offline.package(&missing),
        Err(Error::MissingSource(_))
    ));

    fs::write(
        cache
            .path()
            .join(format!("foreign-archives/sha256-{}", sha256(&archive))),
        b"tampered",
    )
    .unwrap();
    assert!(offline.package(&package.id).is_err());
}

#[test]
fn overlays_match_upstream_versions_ignoring_build_metadata() {
    let version = |text: &str| text.parse::<Version>().unwrap();
    assert!(same_release(&version("1.0.0+port.2"), &version("1.0.0")));
    assert!(!same_release(
        &version("1.0.0-rc.1+port.2"),
        &version("1.0.0")
    ));
    assert!(!same_release(&version("1.0.1"), &version("1.0.0")));
}

#[test]
fn overlays_replace_upstream_versions_and_serve_their_archives() {
    let root = tempfile::tempdir().unwrap();
    let index = root.path().join("index");
    let overlay = root.path().join("overlay");
    fs::create_dir_all(index.join("ports")).unwrap();
    fs::create_dir_all(overlay.join("index/conan")).unwrap();
    let patched = b"reviewed patched archive";
    fs::write(overlay.join("demo.tar.gz"), patched).unwrap();
    fs::write(
        overlay.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://overlay.example/'\n",
    )
    .unwrap();
    fs::write(
        overlay.join("index/conan/demo.toml"),
        format!(
            "[[version]]\nversion = '2.0.0'\nchecksum = '{}'\narchive = 'demo.tar.gz'\nbuild = {{ backend = 'recipe' }}\n[[version.dependency]]\nname = 'conan/base'\nreq = '^1'\n[[version]]\nversion = '4.0.0'\nchecksum = '{0}'\narchive = 'demo.tar.gz'\nyanked = true\n",
            Digest::of(patched)
        ),
    )
    .unwrap();
    fs::write(
        index.join("ports/demo"),
        format!(
            "2.0.0 https://unreachable.invalid/a.tar.gz 00\n3.0.0 !needs overlay\n4.0.0 https://unreachable.invalid/b.tar.gz {}",
            "a".repeat(64)
        ),
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let registry = ForeignRegistry::open(
        conan(),
        index.to_str().unwrap(),
        cache.path(),
        true,
        Some(LocalRegistry::open(&overlay).unwrap()),
        Box::new(Lines),
    )
    .unwrap();
    let packages = registry.versions(&"conan/demo".parse().unwrap()).unwrap();
    assert_eq!(packages.len(), 1);
    let package = &packages[0];
    assert_eq!(package.id.source, conan());
    assert_eq!(package.dependencies[0].source, conan());
    assert_eq!(package.build.backend, "recipe");
    assert_eq!(registry.package(&package.id).unwrap(), *package);
    let elsewhere = PackageId {
        source: SourceId::default_registry(),
        ..package.id.clone()
    };
    assert!(matches!(
        registry.package(&elsewhere),
        Err(Error::MissingSource(_))
    ));
    let uncached = tempfile::tempdir().unwrap();
    let offline = ForeignRegistry::new(
        conan(),
        "http://127.0.0.1:9/",
        uncached.path(),
        true,
        Some(LocalRegistry::open(&overlay).unwrap()),
        Box::new(Lines),
        false,
    )
    .unwrap();
    assert_eq!(
        offline.versions(&"conan/demo".parse().unwrap()).unwrap(),
        packages
    );
    let cas_dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(cas_dir.path()).unwrap();
    registry
        .fetch_source(&package.id, &package.checksum, &cas)
        .unwrap();
    cas.verify(&Digest::of(patched)).unwrap();
    // A yanked overlay version withholds the upstream release of the same version.
    assert!(packages.iter().all(|package| package.id.version.major != 4));
    for path in [
        "../outside",
        "//evil.example/x",
        "a/%2e%2e/b",
        "a/./b",
        "a\\b",
    ] {
        assert!(registry.read(path).is_err(), "{path}");
    }
    fs::write(index.join("ports/binary"), [0xff, 0xfe]).unwrap();
    let error = registry.read("ports/binary").unwrap_err();
    assert!(error.to_string().contains("not UTF-8"), "{error}");
    assert!(
        ForeignRegistry::open(
            SourceId::default_registry(),
            index.to_str().unwrap(),
            cache.path(),
            true,
            None,
            Box::new(Lines),
        )
        .is_err()
    );
}

#[test]
fn non_utf8_http_metadata_is_an_index_error() {
    let (base, _) = serve(BTreeMap::from([("ports/binary".into(), vec![0xff, 0xfe])]));
    let cache = tempfile::tempdir().unwrap();
    let registry = ForeignRegistry::new(
        conan(),
        &base,
        cache.path(),
        false,
        None,
        Box::new(Lines),
        false,
    )
    .unwrap();
    // An index error only makes that folder or port unusable, unlike a request failure.
    assert!(matches!(
        registry.read("ports/binary"),
        Err(Error::Index(message)) if message.contains("not UTF-8")
    ));
}

#[test]
fn sweep_removes_only_old_unreferenced_archives() {
    let cache = tempfile::tempdir().unwrap();
    let dir = cache.path().join("foreign-archives");
    fs::create_dir_all(&dir).unwrap();
    let old = SystemTime::now() - Duration::from_secs(7200);
    for (name, body, modified) in [
        ("kept", b"locked".as_slice(), old),
        ("stale", b"obsolete".as_slice(), old),
        ("fresh", b"in flight".as_slice(), SystemTime::now()),
    ] {
        fs::File::create(dir.join(name))
            .and_then(|mut file| file.write_all(body).and(Ok(file)))
            .and_then(|file| file.set_modified(modified))
            .unwrap();
    }
    let marked = BTreeSet::from([Digest::of(b"locked")]);
    assert_eq!(
        ForeignRegistry::sweep_archives(cache.path(), &marked, true).unwrap(),
        (1, 8)
    );
    assert!(dir.join("stale").exists());
    assert_eq!(
        ForeignRegistry::sweep_archives(cache.path(), &marked, false).unwrap(),
        (1, 8)
    );
    let mut left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["fresh", "kept"]);
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        ForeignRegistry::sweep_archives(empty.path(), &marked, false).unwrap(),
        (0, 0)
    );
}
