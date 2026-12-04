use std::collections::BTreeMap;

use boba_cas::LocalCas;
use boba_core::{Digest, PackageId, PackageSummary, SourceId, Version};
use boba_registry::{Error, MemoryRegistry, Registry};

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
