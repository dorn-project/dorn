//! Fixture tests for Session A1 adapters (`hunter`, `cppget`, `cget`).

use std::{collections::BTreeMap, path::Path};

use dorn_core::Version;
use dorn_import::{cget, cppget, hunter};
use dorn_index::Backend;

fn fixtures_dir(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn hunter_parses_cmake_autotools_and_quarantines_pip() {
    let root = fixtures_dir("hunter");
    let mut licenses = BTreeMap::new();
    licenses.insert("fmt".into(), "MIT".into());
    licenses.insert("libffi".into(), "MIT".into());
    licenses.insert("pip_requests".into(), "Apache-2.0".into());

    let mut candidates = Vec::new();
    let mut quarantine = Vec::new();

    hunter::scan_hunter(
        &root,
        "https://github.com/cpp-pm/hunter",
        "b35d531c0a38c24694b207e5ca6cadc75a259c4d",
        &licenses,
        &mut candidates,
        &mut quarantine,
    )
    .unwrap();

    assert_eq!(candidates.len(), 2);

    let fmt = candidates
        .iter()
        .find(|c| c.upstream_name == "fmt")
        .expect("fmt candidate");
    assert_eq!(fmt.version, Version::new(5, 2, 1));
    assert_eq!(fmt.backend, Backend::Cmake);
    assert!(fmt.sha1.is_some());
    assert_eq!(fmt.license, "MIT");
    assert_eq!(
        fmt.homepage.as_deref(),
        Some("https://github.com/fmtlib/fmt")
    );
    assert_eq!(
        fmt.source_url,
        "https://github.com/fmtlib/fmt/archive/5.2.1.tar.gz"
    );
    assert_eq!(
        fmt.options.get("cmake.FMT_TEST").map(String::as_str),
        Some("OFF")
    );

    let libffi = candidates
        .iter()
        .find(|c| c.upstream_name == "libffi")
        .expect("libffi candidate");
    assert_eq!(libffi.version, Version::new(3, 2, 1));
    assert_eq!(libffi.backend, Backend::Autotools);

    assert_eq!(quarantine.len(), 1);
    assert_eq!(quarantine[0].upstream_name, "pip_requests");
    assert_eq!(quarantine[0].category, "non_cpp");
}

#[test]
fn cppget_parses_manifest_and_skips_exe() {
    let root = fixtures_dir("cppget");
    let mut candidates = Vec::new();
    let mut quarantine = Vec::new();

    cppget::scan_cppget(
        &root,
        "https://pkg.cppget.org/1/stable",
        "2026-11-27",
        &mut candidates,
        &mut quarantine,
    )
    .unwrap();

    assert_eq!(candidates.len(), 1);

    let args = candidates
        .iter()
        .find(|c| c.upstream_name == "args")
        .expect("args candidate");
    assert_eq!(args.version, Version::parse("6.4.6+2").unwrap());
    assert_eq!(args.license, "MIT");
    assert_eq!(args.language.as_deref(), Some("c++"));
    assert_eq!(
        args.homepage.as_deref(),
        Some("https://github.com/Taywee/args")
    );
    assert_eq!(
        args.source_url,
        "https://github.com/Taywee/args/archive/6.4.6.tar.gz"
    );
    assert!(args.sha256.is_none() && args.allow_unpinned && args.detect_backend);
    assert!(args.dependencies.is_empty());

    assert_eq!(quarantine.len(), 2);
    assert_eq!(quarantine[0].upstream_name, "libz");
    assert_eq!(quarantine[0].category, "unsupported_archive");
    assert_eq!(quarantine[1].upstream_name, "args-tests");
    assert_eq!(quarantine[1].category, "non_library");
}

#[test]
fn cget_parses_pinned_sources_and_quarantines_unpinned() {
    let root = fixtures_dir("cget");
    let mut licenses = BTreeMap::new();
    licenses.insert("alecthomas/entityx".into(), "MIT".into());
    licenses.insert("jansson".into(), "MIT".into());
    licenses.insert("zlib".into(), "Zlib".into());

    let mut candidates = Vec::new();
    let mut quarantine = Vec::new();

    cget::scan_cget(
        &root,
        "https://github.com/pfultz2/cget-recipes",
        "fdf8adcca76a69c7065b98b6ba226f3304d23381",
        &licenses,
        &mut candidates,
        &mut quarantine,
    )
    .unwrap();

    assert_eq!(candidates.len(), 3);

    let entityx = candidates
        .iter()
        .find(|c| c.upstream_name == "entityx")
        .expect("entityx candidate");
    assert_eq!(entityx.version, Version::new(1, 1, 2));
    assert_eq!(entityx.backend, Backend::Cmake);
    assert_eq!(
        entityx.source_url,
        "https://github.com/alecthomas/entityx/archive/1.1.2.tar.gz"
    );
    assert_eq!(
        entityx.sha256.as_deref(),
        Some("7705235bcb6d25e7eec5d6dbcad143a29834ee3de79d8da02ea2d10ecde35ea9")
    );

    let jansson = candidates
        .iter()
        .find(|c| c.upstream_name == "jansson")
        .expect("jansson candidate");
    assert_eq!(jansson.version, Version::new(2, 9, 0));
    assert_eq!(
        jansson.homepage.as_deref(),
        Some("https://github.com/akheron/jansson")
    );
    assert_eq!(
        jansson.source_url,
        "https://github.com/akheron/jansson/archive/v2.9.tar.gz"
    );
    assert_eq!(
        jansson
            .options
            .get("cmake.JANSSON_BUILD_DOCS")
            .map(String::as_str),
        Some("OFF")
    );
    assert_eq!(jansson.dependencies.len(), 1);
    assert_eq!(jansson.dependencies[0].upstream_name, "boost");

    assert_eq!(quarantine.len(), 1);
    let q_rang = quarantine
        .iter()
        .find(|q| q.upstream_name == "rang")
        .expect("rang quarantined");
    assert_eq!(q_rang.category, "unpinned_source");

    let zlib = candidates
        .iter()
        .find(|c| c.upstream_name == "zlib")
        .expect("pinned HTTP metadata retained");
    assert!(zlib.source_url.starts_with("http://"));
    assert!(zlib.sha256.is_some());
}
