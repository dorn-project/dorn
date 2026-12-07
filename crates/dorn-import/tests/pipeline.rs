use std::{collections::BTreeMap, fs};

use dorn_import::{
    ImportConfig, RunOptions, SourceConfig,
    archive::{ArchiveCache, verify_archive_bytes},
    model::Ecosystem,
    run_import, validate_registry_dir,
};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest as _, Sha256, Sha512};

fn make_tar_gz_with_file(dir: &str, filename: &str, data: &[u8]) -> (Vec<u8>, String, String) {
    let encoder = GzEncoder::new(Vec::new(), Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, format!("{dir}/{filename}"), data)
        .unwrap();
    let bytes = builder.into_inner().unwrap().finish().unwrap();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sha512: String = Sha512::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (bytes, sha256, sha512)
}

fn make_tar_gz(dir: &str) -> (Vec<u8>, String, String) {
    make_tar_gz_with_file(
        dir,
        "CMakeLists.txt",
        b"cmake_minimum_required(VERSION 3.16)\nproject(demo)\n",
    )
}

#[test]
fn rejects_enabled_source_without_an_adapter() {
    let config: ImportConfig = toml::from_str(
        r#"
        [[sources]]
        ecosystem = "clib"
        path = "snapshot"
        upstream_url = "https://example.org/metadata"
        upstream_revision = "snapshot-sha256"
        "#,
    )
    .unwrap();
    assert_eq!(config.sources[0].ecosystem, Ecosystem::Clib);
    let output = tempfile::tempdir().unwrap();
    let err = run_import(&config, output.path(), &RunOptions::default()).unwrap_err();
    assert_eq!(err, "no adapter for ecosystem clib");
}

#[test]
fn end_to_end_multi_ecosystem_dedup_quarantine_and_idempotency() {
    let root = tempfile::tempdir().unwrap();
    let (tar_1_0, sha256_1_0, sha512_1_0) = make_tar_gz("zlib-1.3.1");
    let (tar_1_2, sha256_1_2, _) = make_tar_gz("zlib-1.2.13");
    let (tar_fmt, _, _) = make_tar_gz("fmt-10.2.1");
    let (tar_xmake, sha256_xmake, _) = make_tar_gz("tiny-1.0.0");
    let (tar_spack, sha256_spack, _) = make_tar_gz("hpc-2.0.0");
    let (tar_wrap, sha256_wrap, _) =
        make_tar_gz_with_file("inih-58.0.0", "meson.build", b"project('inih', 'c')\n");

    // 1. ConanCenter fixture: zlib (1.3.1 + 1.2.13 with patch) + broken dynamic recipe
    let conan_dir = root.path().join("conan");
    let zlib_all = conan_dir.join("recipes/zlib/all");
    fs::create_dir_all(zlib_all.join("patches")).unwrap();
    fs::write(
        conan_dir.join("recipes/zlib/config.yml"),
        "versions:\n  \"1.3.1\":\n    folder: all\n  \"1.2.13\":\n    folder: all\n",
    )
    .unwrap();
    fs::write(
        zlib_all.join("conanfile.py"),
        r#"from conan import ConanFile
from conan.tools.cmake import CMake, CMakeToolchain, cmake_layout

class ZlibConan(ConanFile):
    name = "zlib"
    license = "Zlib"
    homepage = "https://github.com/madler/zlib"

    def layout(self):
        cmake_layout(self)

    def generate(self):
        tc = CMakeToolchain(self)
        tc.cache_variables["ZLIB_BUILD_EXAMPLES"] = False
        tc.generate()

    def build(self):
        cmake = CMake(self)
        cmake.configure()
        cmake.build()

    def package(self):
        cmake = CMake(self)
        cmake.install()
"#,
    )
    .unwrap();
    fs::write(
        zlib_all.join("patches/fix.patch"),
        "--- a/CMakeLists.txt\n+++ b/CMakeLists.txt\n@@ -1,1 +1,1 @@\n-old\n+new\n",
    )
    .unwrap();
    fs::write(
        zlib_all.join("conandata.yml"),
        format!(
            r#"sources:
  "1.3.1":
    url: "https://github.com/madler/zlib/archive/v1.3.1.tar.gz"
    sha256: "{sha256_1_0}"
  "1.2.13":
    url: "https://github.com/madler/zlib/archive/v1.2.13.tar.gz"
    sha256: "{sha256_1_2}"
patches:
  "1.2.13":
    - patch_file: "patches/fix.patch"
"#
        ),
    )
    .unwrap();

    // Dynamic Conan recipe -> must be quarantined
    let dyn_all = conan_dir.join("recipes/dynamicpkg/all");
    fs::create_dir_all(&dyn_all).unwrap();
    fs::write(
        conan_dir.join("recipes/dynamicpkg/config.yml"),
        "versions:\n  \"1.0.0\":\n    folder: all\n",
    )
    .unwrap();
    fs::write(
        dyn_all.join("conanfile.py"),
        "class Dyn(ConanFile):\n    name = \"dynamicpkg\"\n    license = \"MIT\"\n    def build(self):\n        replace_in_file(self, 'a', 'b', 'c')\n        cmake = CMake(self)\n",
    )
    .unwrap();
    fs::write(
        dyn_all.join("conandata.yml"),
        format!("sources:\n  \"1.0.0\":\n    url: \"https://example.test/dyn.tar.gz\"\n    sha256: \"{sha256_1_0}\"\n"),
    )
    .unwrap();

    // 2. vcpkg fixture: zlib 1.3.1 (overlaps Conan -> vcpkg wins by faithfulness!) + fmt
    let vcpkg_dir = root.path().join("vcpkg");
    let vcpkg_zlib = vcpkg_dir.join("ports/zlib");
    fs::create_dir_all(&vcpkg_zlib).unwrap();
    fs::write(
        vcpkg_zlib.join("vcpkg.json"),
        r#"{"name":"zlib","version":"1.3.1","license":"Zlib","homepage":"https://github.com/madler/zlib"}"#,
    )
    .unwrap();
    fs::write(
        vcpkg_zlib.join("portfile.cmake"),
        format!(
            "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO madler/zlib REF v1.3.1 SHA512 {sha512_1_0})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\" OPTIONS -DSKIP_INSTALL_FILES=ON)\nvcpkg_cmake_install()\n"
        ),
    )
    .unwrap();

    let vcpkg_fmt = vcpkg_dir.join("ports/fmt");
    fs::create_dir_all(&vcpkg_fmt).unwrap();
    fs::write(
        vcpkg_fmt.join("vcpkg.json"),
        r#"{"name":"fmt","version":"10.2.1","license":"MIT","homepage":"https://github.com/fmtlib/fmt","dependencies":[{"name":"zlib","platform":"linux"}]}"#,
    )
    .unwrap();
    let sha512_fmt: String = Sha512::digest(&tar_fmt)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    fs::write(
        vcpkg_fmt.join("portfile.cmake"),
        format!(
            "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO fmtlib/fmt REF 10.2.1 SHA512 {sha512_fmt})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\n"
        ),
    )
    .unwrap();

    // 3. Xmake fixture: unique package `tiny`
    let xmake_dir = root.path().join("xmake");
    let xmake_tiny = xmake_dir.join("packages/t/tiny");
    fs::create_dir_all(&xmake_tiny).unwrap();
    fs::write(
        xmake_tiny.join("xmake.lua"),
        format!(
            r#"package("tiny")
    set_homepage("https://github.com/example/tiny")
    set_license("MIT")
    add_urls("https://github.com/example/tiny/archive/v$(version).tar.gz")
    add_versions("1.0.0", "{sha256_xmake}")
    on_install(function (package)
        import("package.tools.cmake").install(package, {{}})
    end)
"#
        ),
    )
    .unwrap();

    // 4. Spack fixture: unique package `hpc`
    let spack_dir = root.path().join("spack");
    let spack_hpc = spack_dir.join("var/spack/repos/builtin/packages/hpc");
    fs::create_dir_all(&spack_hpc).unwrap();
    fs::write(
        spack_hpc.join("package.py"),
        format!(
            r#"class Hpc(CMakePackage):
    homepage = "https://github.com/example/hpc"
    url = "https://github.com/example/hpc/archive/v2.0.0.tar.gz"
    license("BSD-3-Clause")
    version("2.0.0", sha256="{sha256_spack}")
"#
        ),
    )
    .unwrap();

    // 5. WrapDB fixture: unique package `inih`
    let wrap_dir = root.path().join("wrapdb");
    fs::create_dir_all(wrap_dir.join("subprojects")).unwrap();
    fs::write(
        wrap_dir.join("releases.json"),
        r#"{"inih":{"versions":["58.0.0-1"],"dependency_names":["inih"]}}"#,
    )
    .unwrap();
    fs::write(
        wrap_dir.join("subprojects/inih.wrap"),
        format!(
            "[wrap-file]\ndirectory = inih-58.0.0\nsource_url = https://github.com/benhoyt/inih/archive/r58.tar.gz\nsource_hash = {sha256_wrap}\n"
        ),
    )
    .unwrap();

    // Pre-populate archive cache offline with real verified archive bytes.
    let cache_path = root.path().join("cache.json");
    let mut cache = ArchiveCache::default();
    type ArchiveEntry<'a> = (&'a str, &'a [u8], Option<&'a str>, Option<&'a str>);
    let entries: &[ArchiveEntry<'_>] = &[
        (
            "https://github.com/madler/zlib/archive/v1.3.1.tar.gz",
            &tar_1_0,
            None,
            Some(&sha512_1_0),
        ),
        (
            "https://github.com/madler/zlib/archive/v1.3.1.tar.gz",
            &tar_1_0,
            Some(&sha256_1_0),
            None,
        ),
        (
            "https://github.com/madler/zlib/archive/v1.2.13.tar.gz",
            &tar_1_2,
            Some(&sha256_1_2),
            None,
        ),
        (
            "https://github.com/fmtlib/fmt/archive/10.2.1.tar.gz",
            &tar_fmt,
            None,
            Some(&sha512_fmt),
        ),
        (
            "https://github.com/example/tiny/archive/v1.0.0.tar.gz",
            &tar_xmake,
            Some(&sha256_xmake),
            None,
        ),
        (
            "https://github.com/example/hpc/archive/v2.0.0.tar.gz",
            &tar_spack,
            Some(&sha256_spack),
            None,
        ),
        (
            "https://github.com/benhoyt/inih/archive/r58.tar.gz",
            &tar_wrap,
            Some(&sha256_wrap),
            None,
        ),
    ];
    for (url, bytes, s256, s512) in entries {
        let verified = verify_archive_bytes(bytes, *s256, *s512).unwrap();
        cache.insert(url, *s256, *s512, verified);
    }
    cache.save(&cache_path).unwrap();

    let mut wrapdb_licenses = BTreeMap::new();
    wrapdb_licenses.insert("inih".into(), "BSD-3-Clause".into());

    let cfg = ImportConfig {
        sources: vec![
            SourceConfig {
                ecosystem: Ecosystem::Conan,
                path: conan_dir,
                upstream_url: "https://github.com/conan-io/conan-center-index".into(),
                upstream_revision: "1111111111111111111111111111111111111111".into(),
                enabled: true,
            },
            SourceConfig {
                ecosystem: Ecosystem::Vcpkg,
                path: vcpkg_dir,
                upstream_url: "https://github.com/microsoft/vcpkg".into(),
                upstream_revision: "2222222222222222222222222222222222222222".into(),
                enabled: true,
            },
            SourceConfig {
                ecosystem: Ecosystem::Xmake,
                path: xmake_dir,
                upstream_url: "https://github.com/xmake-io/xmake-repo".into(),
                upstream_revision: "3333333333333333333333333333333333333333".into(),
                enabled: true,
            },
            SourceConfig {
                ecosystem: Ecosystem::Spack,
                path: spack_dir,
                upstream_url: "https://github.com/spack/spack".into(),
                upstream_revision: "4444444444444444444444444444444444444444".into(),
                enabled: true,
            },
            SourceConfig {
                ecosystem: Ecosystem::Wrapdb,
                path: wrap_dir,
                upstream_url: "https://github.com/mesonbuild/wrapdb".into(),
                upstream_revision: "5555555555555555555555555555555555555555".into(),
                enabled: true,
            },
        ],
        canonical_names: BTreeMap::new(),
        wrapdb_licenses,
        hunter_licenses: BTreeMap::new(),
        cget_licenses: BTreeMap::new(),
        allowed_licenses: ["BSD-3-Clause", "MIT", "Zlib"].map(str::to_owned).into(),
        deny_packages: Vec::new(),
        max_versions_per_package: None,
    };

    let out = root.path().join("registry");
    let opts = RunOptions {
        verify_archives: false,
        jobs: 2,
        limit_packages: None,
        only_packages: Default::default(),
        cache_path: Some(cache_path.clone()),
        authoring_only: false,
        repology: None,
        github_license: None,
        baseline: None,
        repology_baseline: None,
    };

    let stats = run_import(&cfg, &out, &opts).unwrap();
    assert_eq!(stats.published_packages, 5); // zlib, fmt, tiny, hpc, inih
    assert_eq!(stats.published_releases, 6); // zlib has 1.2.13 (conan+patch) + 1.3.1 (vcpkg)
    assert_eq!(stats.deduplicated_overlaps, 1); // zlib 1.3.1 deduplicated across vcpkg + conan

    // Quarantined dynamicpkg must NOT be published
    assert!(
        !out.join(dorn_index::package_index_path(
            &"dynamicpkg".parse().unwrap()
        ))
        .exists()
    );
    assert!(out.join("packages/zlib/index.json").is_file());
    let q_text = fs::read_to_string(out.join("import/reports/quarantine.json")).unwrap();
    assert!(q_text.contains("dynamicpkg"));

    // Provenance for zlib records both ecosystems for 1.3.1
    let prov = fs::read_to_string(out.join("import/provenance/zlib.json")).unwrap();
    assert!(prov.contains("vcpkg"));
    assert!(prov.contains("conan"));

    // Validate the entire generated registry with dorn-index!
    let (v_pkgs, v_rels) = validate_registry_dir(&out).unwrap();
    assert_eq!((v_pkgs, v_rels), (5, 6));

    // CMake releases default cmake.BUILD_SHARED_LIBS=OFF, cmake.BUILD_TESTING=OFF, and cmake.CMAKE_POLICY_VERSION_MINIMUM=3.5 unless overridden.
    let fmt_idx = fs::read_to_string(out.join("packages/fmt/index.json")).unwrap();
    assert!(fmt_idx.contains("\"cmake.BUILD_SHARED_LIBS\":\"OFF\""));
    assert!(fmt_idx.contains("\"cmake.BUILD_TESTING\":\"OFF\""));
    assert!(fmt_idx.contains("\"cmake.CMAKE_POLICY_VERSION_MINIMUM\":\"3.5\""));

    // Idempotent re-run: preserves existing releases byte-for-byte
    let zlib_shard = out.join(dorn_index::package_index_path(&"zlib".parse().unwrap()));
    let zlib_before = fs::read(&zlib_shard).unwrap();
    let repology_dir = root.path().join("repology");
    fs::create_dir(&repology_dir).unwrap();
    fs::write(
        repology_dir.join("repology-v1.json"),
        r#"{"requests":[],"versions":{},"names":{"vcpkg":{"zlib":{"checked_at":1,"value":"renamed-zlib"}}}}"#,
    )
    .unwrap();
    let stats2 = run_import(
        &cfg,
        &out,
        &RunOptions {
            repology: Some(dorn_import::repology::Options {
                cache_dir: repology_dir,
                budget: 0,
                offline: true,
            }),
            cache_path: opts.cache_path.clone(),
            verify_archives: false,
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert_eq!(stats2.preserved_existing_releases, 6);
    let zlib_after = fs::read(&zlib_shard).unwrap();
    assert_eq!(zlib_before, zlib_after);
    assert!(!out.join("packages/renamed-zlib").exists());

    let mut advanced = cfg.clone();
    advanced.sources[0].upstream_revision = "new-revision".into();
    let mut without_override = cfg.clone();
    without_override.wrapdb_licenses.clear();
    let incremental = RunOptions {
        baseline: Some(cfg),
        ..opts
    };
    let stats3 = run_import(&advanced, &out, &incremental).unwrap();
    assert!(stats3.raw_candidates_by_ecosystem.is_empty());
    let old_config = RunOptions {
        baseline: Some(without_override),
        ..incremental
    };
    let stats4 = run_import(&advanced, &out, &old_config).unwrap();
    assert_eq!(
        stats4.raw_candidates_by_ecosystem,
        BTreeMap::from([("wrapdb".into(), 1)])
    );
    assert_eq!(stats4.accepted_releases, 1);
}

#[test]
fn quarantines_archive_with_no_root_build_files() {
    let root = tempfile::tempdir().unwrap();
    let xmake_dir = root.path().join("xmake");
    let (tar_empty, sha256_empty, _) =
        make_tar_gz_with_file("nobuild-1.0.0", "README.md", b"# no cmake\n");
    let lua_path = xmake_dir.join("packages/n/nobuild/xmake.lua");
    fs::create_dir_all(lua_path.parent().unwrap()).unwrap();
    fs::write(
        &lua_path,
        format!(
            r#"package("nobuild")
    set_license("MIT")
    add_urls("https://github.com/example/nobuild/archive/v$(version).tar.gz")
    add_versions("1.0.0", "{sha256_empty}")
    on_install(function (package)
        import("package.tools.cmake").install(package, {{}})
    end)
"#
        ),
    )
    .unwrap();

    let cache_path = root.path().join("cache.json");
    let mut cache = ArchiveCache::default();
    let verified = verify_archive_bytes(&tar_empty, Some(&sha256_empty), None).unwrap();
    assert!(verified.root_files_checked);
    assert!(verified.root_files.is_empty());
    cache.insert(
        "https://github.com/example/nobuild/archive/v1.0.0.tar.gz",
        Some(&sha256_empty),
        None,
        verified,
    );
    cache.save(&cache_path).unwrap();

    let cfg = ImportConfig {
        sources: vec![SourceConfig {
            ecosystem: Ecosystem::Xmake,
            path: xmake_dir,
            upstream_url: "https://github.com/xmake-io/xmake-repo".into(),
            upstream_revision: "3333333333333333333333333333333333333333".into(),
            enabled: true,
        }],
        canonical_names: BTreeMap::new(),
        wrapdb_licenses: BTreeMap::new(),
        hunter_licenses: BTreeMap::new(),
        cget_licenses: BTreeMap::new(),
        allowed_licenses: ["MIT".into()].into(),
        deny_packages: Vec::new(),
        max_versions_per_package: None,
    };

    let out = root.path().join("registry");
    let opts = RunOptions {
        verify_archives: false,
        jobs: 1,
        limit_packages: None,
        only_packages: Default::default(),
        cache_path: Some(cache_path),
        authoring_only: true,
        repology: None,
        github_license: None,
        baseline: None,
        repology_baseline: None,
    };
    let stats = run_import(&cfg, &out, &opts).unwrap();
    assert_eq!(stats.published_packages, 0);
    let q_text = fs::read_to_string(out.join("import/reports/quarantine.json")).unwrap();
    assert!(q_text.contains("missing_root_build_file"));
}

#[test]
fn license_policy_checks_expressions_and_uses_release_specific_cached_metadata() {
    let root = tempfile::tempdir().unwrap();
    let wraps = root.path().join("subprojects");
    fs::create_dir(&wraps).unwrap();
    for (name, license) in [
        ("choice", "MIT OR GPL-3.0-only"),
        ("conjunction", "(MIT OR GPL-3.0-only) AND LGPL-2.1-or-later"),
        ("all-required", "MIT AND GPL-3.0-only"),
        ("ambiguous", "BSD"),
        ("cached", ""),
        ("wrong-ref", ""),
    ] {
        let pin = "a".repeat(64);
        fs::write(
            wraps.join(format!("{name}.wrap")),
            format!("[wrap-file]\ndirectory = {name}-1.0.0\nsource_url = https://github.com/test/{name}/archive/refs/tags/v1.0.0.tar.gz\nsource_hash = {pin}\nlicense = {license}\n"),
        )
        .unwrap();
    }
    let config: ImportConfig = toml::from_str(&format!(
        "allowed_licenses = ['MIT', 'LGPL-2.1-or-later']\n[[sources]]\necosystem = 'wrapdb'\npath = {:?}\nupstream_url = 'https://github.com/mesonbuild/wrapdb'\nupstream_revision = 'fixture'\n",
        root.path().to_str().unwrap()
    ))
    .unwrap();
    let license_cache = root.path().join("licenses.json");
    fs::write(
        &license_cache,
        r#"{
          "https://api.github.com/repos/test/cached/license?ref=refs%2Ftags%2Fv1.0.0": {"checked_at": 18446744073709551615, "license": "MIT"},
          "https://api.github.com/repos/test/wrong-ref/license?ref=refs%2Ftags%2Fv2.0.0": {"checked_at": 18446744073709551615, "license": "MIT"}
        }"#,
    )
    .unwrap();
    let out = root.path().join("registry");
    let stats = run_import(
        &config,
        &out,
        &RunOptions {
            verify_archives: false,
            github_license: Some(dorn_import::github_license::Options {
                cache_path: license_cache.clone(),
                budget: 0,
                offline: true,
            }),
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert_eq!(stats.github_license_requests, 0);
    assert_eq!((stats.accepted_packages, stats.accepted_releases), (3, 3));
    let quarantine: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(out.join("import/reports/quarantine.json")).unwrap())
            .unwrap();
    for (name, category) in [
        ("all-required", "license_not_allowed"),
        ("ambiguous", "invalid_license"),
        ("wrong-ref", "missing_license"),
        ("cached", "archive_verification_failed"),
    ] {
        assert!(
            quarantine
                .iter()
                .any(|q| q["upstream_name"] == name && q["category"] == category),
            "{name} should be in {category}: {quarantine:?}"
        );
    }
    let stats = run_import(
        &config,
        &out,
        &RunOptions {
            verify_archives: false,
            only_packages: ["choice".to_owned()].into(),
            github_license: Some(dorn_import::github_license::Options {
                cache_path: license_cache,
                budget: 0,
                offline: true,
            }),
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert_eq!(stats.accepted_releases, 1);
    let quarantine = fs::read_to_string(out.join("import/reports/quarantine.json")).unwrap();
    let quarantine: Vec<serde_json::Value> = serde_json::from_str(&quarantine).unwrap();
    assert!(
        quarantine
            .iter()
            .any(|q| q["upstream_name"] == "cached" && q["category"] == "missing_license")
    );
}

#[test]
fn repology_baseline_keeps_unchanged_candidates_and_filters_ineligible_lookups() {
    let root = tempfile::tempdir().unwrap();
    let baseline = root.path().join("baseline");
    let current = root.path().join("current");
    let (_, _, valid) = make_tar_gz("valid");
    let (bad_archive, _, bad) = make_tar_gz_with_file("bad-root", "README.md", b"no CMake");
    for (name, version, license, pin) in [
        ("unchanged", "1.0.0", "MIT", &valid),
        ("updated", "2.0.0", "MIT", &valid),
        ("rejected-license", "1.0.0", "GPL-3.0-only", &valid),
        ("bad-root", "1.0.0", "MIT", &bad),
    ] {
        for checkout in [&baseline, &current] {
            let version = if checkout == &baseline && name == "updated" {
                "1.0.0"
            } else {
                version
            };
            let port = checkout.join("ports").join(name);
            fs::create_dir_all(&port).unwrap();
            fs::write(
                port.join("vcpkg.json"),
                format!(r#"{{"name":"{name}","version":"{version}","license":"{license}"}}"#),
            )
            .unwrap();
            fs::write(port.join("portfile.cmake"), format!(
                "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO test/{name} REF v{version} SHA512 {pin})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\n"
            )).unwrap();
        }
    }
    let cache_path = root.path().join("archives.json");
    let mut archives = ArchiveCache::default();
    archives.insert(
        "https://github.com/test/bad-root/archive/v1.0.0.tar.gz",
        None,
        Some(&bad),
        verify_archive_bytes(&bad_archive, None, Some(&bad)).unwrap(),
    );
    archives.save(&cache_path).unwrap();
    let config = |path: &std::path::Path, rev| {
        format!(
            "allowed_licenses = ['MIT']\n[[sources]]\necosystem = 'vcpkg'\npath = {:?}\nupstream_url = 'https://example.org/feed'\nupstream_revision = '{rev}'\n",
            path.to_str().unwrap()
        )
    };
    let old = root.path().join("old.toml");
    let new = root.path().join("new.toml");
    fs::write(&old, config(&baseline, "old")).unwrap();
    fs::write(&new, config(&current, "new")).unwrap();
    let out = root.path().join("out");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dorn-import"))
        .arg("run")
        .arg("--config")
        .arg(new)
        .arg("--baseline-config")
        .arg(old)
        .arg("--full-reconciliation")
        .arg("--repology-cache")
        .arg(root.path().join("repology"))
        .arg("--cache")
        .arg(cache_path)
        .arg("--output")
        .arg(out)
        .arg("--offline")
        .output()
        .unwrap();
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{log}");
    assert!(log.contains("Repology: 2 eligible identities"), "{log}");
    let updated = log
        .find("vcpkg/updated (changed=true, ecosystems=1)")
        .unwrap();
    let unchanged = log
        .find("vcpkg/unchanged (changed=false, ecosystems=1)")
        .unwrap();
    assert!(updated < unchanged, "{log}");
}

#[test]
fn incremental_import_corroborates_from_an_unchanged_source() {
    let root = tempfile::tempdir().unwrap();
    let port = root.path().join("vcpkg/ports/demo");
    let apk = root.path().join("alpine/main/demo");
    fs::create_dir_all(&port).unwrap();
    fs::create_dir_all(&apk).unwrap();
    let (_, _, pin) = make_tar_gz("demo");
    fs::write(
        port.join("vcpkg.json"),
        r#"{"name":"demo","version":"1.0.0","license":"MIT"}"#,
    )
    .unwrap();
    fs::write(port.join("portfile.cmake"), format!(
        "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO example/demo REF v1.0.0 SHA512 {pin})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\n"
    )).unwrap();
    fs::write(apk.join("APKBUILD"), format!(
        "pkgname=demo-dev\npkgver=2.0.0\nlicense=MIT\nsource=https://github.com/example/demo/archive/v2.0.0.tar.gz\nsha512sums=\"{pin} v2.0.0.tar.gz\"\n"
    )).unwrap();
    let cfg: ImportConfig = toml::from_str(&format!(
        "allowed_licenses = ['MIT']\n[[sources]]\necosystem = 'vcpkg'\npath = {:?}\nupstream_url = 'https://example.org/vcpkg'\nupstream_revision = 'same'\n[[sources]]\necosystem = 'alpine'\npath = {:?}\nupstream_url = 'https://example.org/alpine'\nupstream_revision = 'new'\n",
        root.path().join("vcpkg").to_str().unwrap(), root.path().join("alpine").to_str().unwrap()
    )).unwrap();
    let mut baseline = cfg.clone();
    baseline.sources.pop();
    let out = root.path().join("output");
    let cache_path = root.path().join("archives.json");
    let (archive, _, pin) = make_tar_gz("demo");
    let mut cache = ArchiveCache::default();
    cache.insert(
        "https://github.com/example/demo/archive/v2.0.0.tar.gz",
        None,
        Some(&pin),
        verify_archive_bytes(&archive, None, Some(&pin)).unwrap(),
    );
    cache.save(&cache_path).unwrap();
    let stats = run_import(
        &cfg,
        &out,
        &RunOptions {
            verify_archives: false,
            cache_path: Some(cache_path),
            baseline: Some(baseline),
            ..RunOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        stats.raw_candidates_by_ecosystem,
        BTreeMap::from([("alpine".to_owned(), 1)])
    );
    assert_eq!(stats.accepted_releases, 1);
    assert!(out.join("packages/demo/index.json").is_file());
    assert!(!out.join("packages/demo-dev").exists());
}

#[test]
fn registry_import_options_only_override_new_releases() {
    let root = tempfile::tempdir().unwrap();
    let manifest = root.path().join("packages.manifest");
    let url = "https://example.org/demo.tar.gz";
    let entry = |version| {
        format!(":\nname: demo\nversion: {version}\nlanguage: c++\nlicense: MIT\nsrc-url: {url}\n")
    };
    fs::write(&manifest, format!(": 1\n{}", entry("1.0"))).unwrap();
    let cfg = ImportConfig {
        sources: vec![SourceConfig {
            ecosystem: Ecosystem::Build2,
            path: manifest.clone(),
            upstream_url: "https://pkg.cppget.org/1/stable".into(),
            upstream_revision: "fixture".into(),
            enabled: true,
        }],
        allowed_licenses: ["MIT".into()].into(),
        ..toml::from_str("").unwrap()
    };
    let cache_path = root.path().join("archives.json");
    let mut cache = ArchiveCache::default();
    for version in ["1.0.0", "2.0.0"] {
        let (bytes, hash, _) = make_tar_gz(&format!("demo-{version}"));
        cache.entries.insert(
            format!("{url}|||computed:{version}"),
            verify_archive_bytes(&bytes, Some(&hash), None).unwrap(),
        );
    }
    cache.save(&cache_path).unwrap();
    let opts = RunOptions {
        verify_archives: false,
        cache_path: Some(cache_path),
        ..RunOptions::default()
    };
    let out = root.path().join("registry");
    let index_path = out.join("packages/demo/index.json");
    let options_path = index_path.with_file_name("import.toml");
    run_import(&cfg, &out, &opts).unwrap();
    let before = fs::read(&index_path).unwrap();
    let old = dorn_index::PackageIndex::parse(&before).unwrap();
    fs::write(&manifest, format!(": 1\n{}{}", entry("1.0"), entry("2.0"))).unwrap();

    fs::write(
        &options_path,
        "[build.options]\n\"cmake.DEMO_TEST\" = false\n",
    )
    .unwrap();
    let err = run_import(&cfg, &out, &opts).unwrap_err();
    assert!(
        err.contains("import.toml") && err.contains("expected a string"),
        "{err}"
    );
    assert_eq!(fs::read(&index_path).unwrap(), before);

    let options =
        "[build.options]\n\"cmake.BUILD_TESTING\" = \"ON\"\n\"cmake.DEMO_TEST\" = \"OFF\"\n";
    fs::write(&options_path, options).unwrap();
    let second = out.join("packages/zebra");
    fs::create_dir_all(&second).unwrap();
    fs::write(
        second.join("import.toml"),
        "[build.options]\ninvalid = false\n",
    )
    .unwrap();
    fs::write(
        &manifest,
        format!(
            ": 1\n{}{}{}",
            entry("1.0"),
            entry("2.0"),
            entry("2.0").replace("name: demo", "name: zebra"),
        ),
    )
    .unwrap();
    let err = run_import(&cfg, &out, &opts).unwrap_err();
    assert!(
        err.contains("zebra") && err.contains("expected a string"),
        "{err}"
    );
    assert_eq!(fs::read(&index_path).unwrap(), before);
    assert!(!second.join("index.json").exists());

    fs::write(&manifest, format!(": 1\n{}{}", entry("1.0"), entry("2.0"))).unwrap();
    let stats = run_import(&cfg, &out, &opts).unwrap();
    assert_eq!(
        (stats.preserved_existing_releases, stats.published_releases),
        (1, 2)
    );
    let new = dorn_index::PackageIndex::parse(&fs::read(&index_path).unwrap()).unwrap();
    assert_eq!(new.versions[0], old.versions[0]);
    assert_eq!(new.versions[1].version.to_string(), "2.0.0");
    assert_eq!(new.versions[1].build.options["cmake.BUILD_TESTING"], "ON");
    assert_eq!(new.versions[1].build.options["cmake.DEMO_TEST"], "OFF");
    assert_eq!(
        new.versions[1].build.options["cmake.BUILD_SHARED_LIBS"],
        "OFF"
    );
    assert_eq!(fs::read_to_string(options_path).unwrap(), options);
}

#[test]
fn cppget_original_archive_requires_a_supported_root_backend() {
    let root = tempfile::tempdir().unwrap();
    let manifest = root.path().join("packages.manifest");
    let url = "https://example.org/demo-1.0.tar.gz";
    fs::write(
        &manifest,
        format!(": 1\n:\nname: demo\nversion: 1.0\nlanguage: c++\nlicense: MIT\nsrc-url: {url}\n"),
    )
    .unwrap();
    let cfg: ImportConfig = toml::from_str(&format!(
        "allowed_licenses = ['MIT']\n[[sources]]\necosystem = 'build2'\npath = {:?}\nupstream_url = 'https://pkg.cppget.org/1/stable'\nupstream_revision = 'fixture'\n",
        manifest.to_str().unwrap()
    )).unwrap();
    let cache_path = root.path().join("archive.json");
    let opts = RunOptions {
        verify_archives: false,
        jobs: 1,
        limit_packages: None,
        only_packages: Default::default(),
        cache_path: Some(cache_path.clone()),
        authoring_only: true,
        repology: None,
        github_license: None,
        baseline: None,
        repology_baseline: None,
    };
    for (file, expected) in [("README.md", 0), ("meson.build", 1)] {
        let (bytes, hash, _) = make_tar_gz_with_file("demo", file, b"fixture");
        let mut cache = ArchiveCache::default();
        cache.entries.insert(
            format!("{url}|||computed:1.0.0"),
            verify_archive_bytes(&bytes, Some(&hash), None).unwrap(),
        );
        cache.save(&cache_path).unwrap();
        let out = root.path().join(file);
        assert_eq!(
            run_import(&cfg, &out, &opts).unwrap().published_releases,
            expected
        );
        if expected == 1 {
            let shard = fs::read_to_string(out.join("packages/demo/index.json")).unwrap();
            assert!(shard.contains("\"backend\":\"meson\""));
        } else {
            let report = fs::read_to_string(out.join("import/reports/quarantine.json")).unwrap();
            assert!(report.contains("missing_root_build_file"));
        }
    }
    let mut contents = fs::read_to_string(&manifest).unwrap();
    contents.push_str(&format!(
        ":\nname: demo\nversion: 2.0\nlanguage: c++\nlicense: MIT\nsrc-url: {url}\n"
    ));
    fs::write(&manifest, contents).unwrap();
    let out = root.path().join("meson.build");
    let stats = run_import(&cfg, &out, &opts).unwrap();
    assert_eq!((stats.accepted_releases, stats.published_releases), (2, 1));
    let provenance = out.join("import/provenance/demo.json");
    let old: serde_json::Value = serde_json::from_slice(&fs::read(&provenance).unwrap()).unwrap();
    let (bytes, hash, _) = make_tar_gz_with_file("demo", "meson.build", b"second release");
    let mut cache = ArchiveCache::load(&cache_path).unwrap();
    cache.entries.insert(
        format!("{url}|||computed:2.0.0"),
        verify_archive_bytes(&bytes, Some(&hash), None).unwrap(),
    );
    cache.save(&cache_path).unwrap();
    let index = out.join("packages/demo/index.json");
    let before = fs::read(&index).unwrap();
    let valid = fs::read(&provenance).unwrap();
    fs::write(&provenance, "{").unwrap();
    assert!(
        run_import(&cfg, &out, &opts)
            .unwrap_err()
            .contains("parse provenance")
    );
    assert_eq!(fs::read(&index).unwrap(), before);
    fs::write(&provenance, valid).unwrap();
    assert_eq!(run_import(&cfg, &out, &opts).unwrap().published_releases, 2);
    let new: serde_json::Value = serde_json::from_slice(&fs::read(provenance).unwrap()).unwrap();
    assert_eq!(old["versions"]["1.0.0"]["hash_origin"], "computed");
    assert_eq!(new["versions"]["1.0.0"], old["versions"]["1.0.0"]);
    assert_eq!(new["versions"]["2.0.0"]["hash_origin"], "computed");
}
