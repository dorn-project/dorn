//! Fixture tests for the Buildroot, Yocto and OpenWrt static adapters.

use std::collections::BTreeMap;
use std::path::PathBuf;

use dorn_import::model::{QuarantineEntry, RawCandidate};
use dorn_import::{buildroot, openwrt, yocto};
use dorn_index::Backend;

type Scan = fn(
    &std::path::Path,
    &str,
    &str,
    &mut Vec<RawCandidate>,
    &mut Vec<QuarantineEntry>,
) -> Result<(), String>;

fn scan(dir: &str, f: Scan) -> (BTreeMap<String, RawCandidate>, BTreeMap<String, String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(dir);
    let (mut c, mut q) = (Vec::new(), Vec::new());
    f(
        &root,
        "https://example.org/tree",
        "0123abcd",
        &mut c,
        &mut q,
    )
    .unwrap();
    let c = c
        .into_iter()
        .map(|c| (c.upstream_name.clone(), c))
        .collect();
    let q = q
        .into_iter()
        .map(|q| (q.upstream_name, q.category))
        .collect();
    (c, q)
}

fn deps(c: &RawCandidate) -> Vec<&str> {
    c.dependencies
        .iter()
        .map(|d| d.upstream_name.as_str())
        .collect()
}

fn hex(c: char, n: usize) -> String {
    std::iter::repeat_n(c, n).collect()
}

#[test]
fn buildroot_fixtures() {
    let (c, q) = scan("buildroot", buildroot::scan_buildroot);
    let foo = &c["libfoo"];
    assert_eq!(foo.version.to_string(), "1.4.0");
    assert_eq!(
        foo.source_url,
        "https://github.com/example/libfoo/archive/v1.4.0.tar.gz"
    );
    assert_eq!(foo.sha256.as_deref(), Some(hex('a', 64).as_str()));
    assert_eq!(foo.backend, Backend::Cmake);
    assert_eq!(foo.license, "MIT AND BSD-3-Clause");
    assert_eq!(foo.homepage.as_deref(), Some("https://example.org/libfoo"));
    assert_eq!(
        deps(foo),
        ["zlib"],
        "host-* and conditional deps are dropped"
    );
    assert!(foo.patches.is_empty());
    let zlib = &c["zlib"];
    assert_eq!(zlib.source_url, "https://zlib.net/zlib-1.3.1.tar.gz");
    assert_eq!(
        (zlib.sha256.as_deref(), zlib.backend),
        (None, Backend::Autotools)
    );
    assert_eq!(zlib.sha512.as_deref().map(str::len), Some(128));
    assert_eq!(c.len(), 4);
    assert_eq!(q["pyfoo"], "unsupported_language");
    assert_eq!(q["gitfoo"], "vcs_source");
    assert!(c["xzfoo"].source_url.ends_with(".tar.xz"));
    assert!(c["httpfoo"].source_url.starts_with("http://"));
    assert_eq!(c["xzfoo"].license, "(GPL-3.0-only OR Apache-2.0) AND MIT");
}

#[test]
#[cfg(unix)]
fn yocto_quarantines_an_include_outside_the_snapshot() {
    let snapshot = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    let recipes = snapshot.path().join("recipes-demo");
    std::fs::create_dir(&recipes).unwrap();
    std::fs::write(recipes.join("demo_1.0.bb"), "require values.inc\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), recipes.join("values.inc")).unwrap();
    let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
    yocto::scan_yocto(
        snapshot.path(),
        "https://example.org/tree",
        "fixture",
        &mut candidates,
        &mut quarantine,
    )
    .unwrap();
    assert!(candidates.is_empty());
    assert_eq!(quarantine.len(), 1);
    assert_eq!(quarantine[0].category, "parse_error");
    assert_eq!(
        quarantine[0].reason,
        "Yocto recipe or include escapes snapshot"
    );
}

#[test]
fn yocto_fixtures() {
    let (c, q) = scan("yocto", yocto::scan_yocto);
    let bar = &c["libbar"];
    assert_eq!(bar.version.to_string(), "1.2.3");
    assert_eq!(
        bar.source_url,
        "https://github.com/example/libbar/archive/v1.2.3.tar.gz"
    );
    assert_eq!(bar.backend, Backend::Cmake);
    assert_eq!(bar.license, "MIT AND BSD-3-Clause");
    assert_eq!(
        deps(bar),
        ["lz4", "zlib", "libfoo"],
        "virtual/, -native and overrides are dropped"
    );
    assert!(bar.patches.is_empty(), "file:// patches are never imported");
    let baz = &c["baz"];
    assert_eq!(
        baz.source_url,
        "https://ftpmirror.gnu.org/baz/baz-2.0.tar.gz"
    );
    assert_eq!(baz.sha256.as_deref(), Some(hex('b', 64).as_str()));
    assert_eq!(baz.backend, Backend::Autotools);
    assert_eq!(c.len(), 2);
    assert_eq!(q["gitlib"], "vcs_source");
    assert_eq!(q["dyn"], "dynamic_recipe");
    assert_eq!(q["pytool"], "unsupported_language");
}

#[test]
fn openwrt_fixtures() {
    let (c, q) = scan("openwrt", openwrt::scan_openwrt);
    let qux = &c["libqux"];
    assert_eq!(qux.version.to_string(), "0.9.1");
    assert_eq!(
        qux.source_url,
        "https://github.com/example/libqux/archive/v0.9.1.tar.gz"
    );
    assert_eq!(qux.license, "Apache-2.0 AND MIT");
    assert_eq!(qux.backend, Backend::Cmake);
    assert_eq!(qux.homepage.as_deref(), Some("https://example.org/libqux"));
    assert_eq!(
        deps(qux),
        ["openssl"],
        "binary names map to source packages; libc/conditional deps drop"
    );
    let ssl = &c["openssl"];
    assert_eq!(
        ssl.source_url, "https://example.org/source/openssl-3.5.4.tar.gz",
        "first HTTPS mirror wins"
    );
    assert_eq!(
        ssl.license, "Apache-2.0",
        "falls back to per-package LICENSE"
    );
    assert_eq!(ssl.backend, Backend::Autotools);
    assert_eq!(c.len(), 2);
    assert_eq!(q["gitpkg"], "vcs_source");
    assert_eq!(q["gotool"], "unsupported_language");
}
