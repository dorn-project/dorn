use std::{fs, path::Path};

use dorn_import::{
    alpine, arch, conda_forge, debian,
    model::{Ecosystem, QuarantineEntry, RawCandidate},
    msys2,
};
use dorn_index::Backend;

type Scan =
    fn(&Path, &str, &str, &mut Vec<RawCandidate>, &mut Vec<QuarantineEntry>) -> Result<(), String>;

fn scan(f: Scan, files: &[(&str, &str)]) -> (Vec<RawCandidate>, Vec<QuarantineEntry>) {
    let root = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
    f(
        root.path(),
        "https://example.org/tree",
        "0123abcd",
        &mut candidates,
        &mut quarantine,
    )
    .unwrap();
    (candidates, quarantine)
}

#[test]
fn alpine_quarantines_explicit_unmappable_license() {
    let recipe = include_str!("fixtures/distro/APKBUILD")
        .replace("license=\"MIT\"", "license=\"Custom Terms\"");
    let (candidates, quarantine) = scan(alpine::scan_alpine, &[("main/tiny/APKBUILD", &recipe)]);
    assert!(candidates.is_empty());
    assert_eq!(quarantine.len(), 1);
    assert_eq!(quarantine[0].category, "invalid_license");
}

#[test]
fn alpine_uses_named_sha512_and_records_missing_pin() {
    let text = include_str!("fixtures/distro/APKBUILD");
    let (c, q) = scan(
        alpine::scan_alpine,
        &[
            ("main/tiny/APKBUILD", text),
            (
                "community/broken/APKBUILD",
                &text.replace("tiny-1.2.3.tar.gz", "other.tar.gz"),
            ),
        ],
    );
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].ecosystem, Ecosystem::Alpine);
    assert_eq!(c[0].upstream_name, "tiny");
    assert_eq!(c[0].upstream_ref, "main/tiny/APKBUILD");
    assert_eq!(c[0].upstream_url, "https://example.org/tree");
    assert_eq!(c[0].upstream_revision, "0123abcd");
    assert_eq!(c[0].version.to_string(), "1.2.3");
    assert_eq!(c[0].homepage.as_deref(), Some("https://example.org"));
    assert_eq!(
        c[0].source_url,
        "https://example.org/releases/tiny-1.2.3.tar.gz"
    );
    assert_eq!(c[0].sha512, Some("a".repeat(128)));
    assert!(c[0].detect_backend);
    assert_eq!(c[0].backend, Backend::Autotools);
    assert!(c[0].patches.is_empty());
    assert_eq!(c[0].dependencies[0].upstream_name, "zlib-dev");
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].ecosystem, Ecosystem::Alpine);
    assert_eq!(q[0].upstream_ref, "community/broken/APKBUILD");
    assert!(q[0].reason.contains("SHA-512"));
}

#[test]
fn arch_keeps_pinned_http_xz_and_quarantines_b2_vcs_and_lzip() {
    let text = include_str!("fixtures/distro/.SRCINFO");
    let xz = text
        .replace(".tar.gz", ".tar.xz")
        .replace("https://", "http://");
    let b2 = text.replace("sha256sums", "b2sums");
    let vcs = text.replacen(
        "https://example.org/releases/tiny-1.2.3.tar.gz",
        "git+https://example.org/tiny.git#tag=1.2.3",
        1,
    );
    let lzip = text.replace(".tar.gz", ".tar.lz");
    let (c, q) = scan(
        arch::scan_arch,
        &[
            ("tiny/.SRCINFO", &xz),
            ("b2/.SRCINFO", &b2),
            ("vcs/.SRCINFO", &vcs),
            ("lzip/.SRCINFO", &lzip),
        ],
    );
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].ecosystem, Ecosystem::Arch);
    assert_eq!(
        c[0].source_url,
        "http://example.org/releases/tiny-1.2.3.tar.xz"
    );
    assert_eq!(c[0].sha256, Some("b".repeat(64)));
    assert_eq!(c[0].dependencies.len(), 1);
    assert_eq!(c[0].dependencies[0].upstream_name, "zlib");
    assert_eq!(q.len(), 3);
    assert!(
        q.iter()
            .any(|q| q.reason.contains("SHA-1, SHA-256 or SHA-512"))
    );
    assert!(q.iter().any(|q| q.reason.contains("VCS source")));
    assert!(q.iter().any(|q| q.reason.contains(".tar.lz")));
}

#[test]
fn msys2_accepts_sha1_for_bzip2_but_does_not_execute_shell() {
    let text = include_str!("fixtures/distro/PKGBUILD");
    let sha1 = text
        .replace("sha256sums", "sha1sums")
        .replace(".tar.gz", ".tar.bz2")
        .replace(&"c".repeat(64), &"c".repeat(40))
        .replace(&"f".repeat(64), &"f".repeat(40));
    let dynamic = text.replace("pkgver=1.2.3", "pkgver=$(printf 1.2.3)");
    let (c, q) = scan(
        msys2::scan_msys2,
        &[("tiny/PKGBUILD", &sha1), ("dynamic/PKGBUILD", &dynamic)],
    );
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].ecosystem, Ecosystem::Msys2);
    assert!(c[0].detect_backend);
    assert_eq!(c[0].backend, Backend::Cmake);
    assert_eq!(c[0].upstream_name, "tiny");
    assert_eq!(c[0].license, "MIT");
    assert_eq!(c[0].sha1, Some("c".repeat(40)));
    assert_eq!(c[0].sha256, None);
    assert!(c[0].source_url.ends_with(".tar.bz2"));
    assert_eq!(c[0].dependencies[0].upstream_name, "zlib");
    assert_eq!(q.len(), 1);
    assert!(q[0].reason.contains("dynamic"));
}

#[test]
fn conda_preserves_the_rendered_version_text() {
    let recipe = include_str!("fixtures/distro/recipe.yaml").replace("1.2.3", "1.10");
    let (c, q) = scan(
        conda_forge::scan_conda_forge,
        &[("other-feedstock/recipe/recipe.yaml", &recipe)],
    );
    assert!(q.is_empty(), "{q:?}");
    assert_eq!(c[0].version.to_string(), "1.10.0");
    assert!(c[0].source_url.ends_with("other-1.10.tar.zst"));
}

#[test]
fn conda_forge_scans_both_formats_and_quarantines_ambiguous_sources() {
    let meta = include_str!("fixtures/distro/meta.yaml");
    let v1 = include_str!("fixtures/distro/recipe.yaml");
    let dynamic = v1.replace("{{ context_version }}", "{{ context_version | string }}");
    let multi = v1.replace("source:\n  url:", "source:\n- url:").replace(
        "\nbuild:",
        "\n- url: https://example.org/extra.tar.gz\nbuild:",
    );
    let non_native = meta.replace("compiler('cxx')", "compiler('fortran')");
    let split = v1.replace(
        "requirements:\n  build:\n    - ${{ compiler('c') }}\n    - cmake",
        "outputs:\n  - package:\n      name: other\n    requirements:\n      build:\n        - ${{ compiler('c') }}\n        - cmake\n  - package:\n      name: other-python\n    requirements:\n      run:\n        - python",
    );
    let (c, q) = scan(
        conda_forge::scan_conda_forge,
        &[
            ("tiny-feedstock/recipe/meta.yaml", meta),
            ("other-feedstock/recipe/recipe.yaml", v1),
            ("zsplit-feedstock/recipe/recipe.yaml", &split),
            ("dynamic-feedstock/recipe/recipe.yaml", &dynamic),
            ("multi-feedstock/recipe/recipe.yaml", &multi),
            ("non-native-feedstock/recipe/meta.yaml", &non_native),
        ],
    );
    assert_eq!(c.len(), 3, "{q:?}");
    assert!(
        c.iter()
            .all(|c| c.ecosystem == Ecosystem::CondaForge && c.backend == Backend::Cmake)
    );
    assert_eq!(c[0].language.as_deref(), Some("c"));
    assert_eq!(c[0].source_url, "http://example.org/other-1.2.3.tar.zst");
    assert_eq!(c[1].language.as_deref(), Some("cpp"));
    assert_eq!(
        c[1].source_url,
        "https://github.com/example/tiny/archive/v1.2.3.tar.gz"
    );
    assert_eq!(c[1].sha256, Some("d".repeat(64)));
    assert_eq!(c[1].dependencies[0].upstream_name, "zlib");
    assert_eq!(c[2].upstream_name, "other");
    assert!(c[2].dependencies.is_empty());
    assert_eq!(q.len(), 3);
    assert!(q.iter().any(|q| q.reason.contains("nonliteral")));
    assert!(q.iter().any(|q| q.reason.contains("single conda source")));
    assert!(q.iter().any(|q| q.reason.contains("C or C++ compiler")));
}

#[test]
fn debian_does_not_attach_the_repacked_orig_hash_to_the_upstream_url() {
    let stanza = include_str!("fixtures/distro/Sources");
    let watch = include_str!("fixtures/distro/watch");
    let repacked = stanza.replace("1.2.3", "1.2.3+ds1");
    let combined = format!("{stanza}\n{repacked}");
    let (c, q) = scan(
        debian::scan_debian,
        &[
            ("Sources", &combined),
            ("metadata/tiny/1_1.2.3-4/debian/watch", watch),
            ("metadata/tiny/1_1.2.3+ds1-4/debian/watch", watch),
            (
                "metadata/tiny/1_1.2.3+ds1-4/debian/copyright",
                "Files: *\nLicense: MIT\n",
            ),
        ],
    );
    assert!(q.is_empty(), "{q:?}");
    assert_eq!(c.len(), 2);
    assert!(c.iter().all(|c| c.ecosystem == Ecosystem::Debian
        && c.version.to_string() == "1.2.3"
        && c.source_url == "https://github.com/example/tiny/archive/refs/tags/v1.2.3.tar.gz"));
    assert_eq!(c[0].sha256, Some("e".repeat(64)));
    assert!(c.iter().all(|c| c.upstream_ref == "Sources#package=tiny"));
    assert_eq!(
        c[0].source_fallback.as_deref(),
        Some("https://github.com/example/tiny/archive/refs/tags/1.2.3.tar.gz")
    );
    assert!(!c[0].allow_unpinned);
    assert!(c[1].allow_unpinned);
    assert_eq!(c[1].sha256, None);
    assert_eq!(c[1].source_fallback, None);
    assert_eq!(c[1].license, "MIT");
    assert_eq!(c[1].dependencies[0].upstream_name, "zlib1g-dev");
    assert!(
        c[1].dependencies
            .iter()
            .all(|dep| dep.upstream_name != "libprofile-dev")
    );
}

#[test]
fn debian_respects_required_v_prefix_in_watch_pattern() {
    let watch = include_str!("fixtures/distro/watch").replace(".*/v?(\\d\\S+)", ".*/v(\\d[^/]+)");
    let (candidates, quarantine) = scan(
        debian::scan_debian,
        &[
            ("Sources", include_str!("fixtures/distro/Sources")),
            ("metadata/tiny/1_1.2.3-4/debian/watch", &watch),
        ],
    );
    assert!(quarantine.is_empty(), "{quarantine:?}");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].source_fallback, None);
}
