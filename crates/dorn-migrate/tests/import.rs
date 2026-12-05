use std::{
    fs,
    path::{Path, PathBuf},
};

use dorn_manifest::Manifest;
use dorn_migrate::{
    Ecosystem::{Conan, Vcpkg},
    run,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn project_import_preserves_versions_features_and_cfg_and_applies_mapping() {
    let out = tempfile::tempdir().unwrap();
    let map = out.path().join("map.toml");
    fs::write(&map, "\"conan:fmt\" = \"vendor/format\"").unwrap();
    let conan = out.path().join("conan");
    run(
        Conan,
        &fixture("conan-project"),
        &conan,
        Some("third-party"),
        Some(&map),
        false,
    )
    .unwrap();
    let manifest = Manifest::from_path(conan.join("dorn.toml")).unwrap();
    let deps = manifest.dependencies();
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0].name.to_string(), "madler/zlib");
    assert_eq!(deps[0].req.to_string(), "=1.3.1");
    assert_eq!(deps[1].name.to_string(), "vendor/format");
    assert_eq!(deps[1].req.to_string(), ">=10.0.0, <12.0.0");
    let report = fs::read_to_string(conan.join("MIGRATION.md")).unwrap();
    assert!(report.contains("skipped tool dependency cmake"));
    assert!(report.contains("zlib/*:shared=True"));

    let vcpkg = out.path().join("vcpkg");
    run(Vcpkg, &fixture("vcpkg-spdlog"), &vcpkg, None, None, false).unwrap();
    let deps = Manifest::from_path(vcpkg.join("dorn.toml"))
        .unwrap()
        .dependencies();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0].req.to_string(), ">=11.0.0");
    assert_eq!(deps[0].features, ["header-only"]);
    assert!(!deps[0].default_features);
    let cfg = deps[0].cfg.as_ref().unwrap();
    assert!(cfg.eval(&"x86_64-macos".parse().unwrap()));
    assert!(!cfg.eval(&"aarch64-macos".parse().unwrap()));
    assert!(!cfg.eval(&"x86_64-linux-gnu".parse().unwrap()));
    let report = fs::read_to_string(vcpkg.join("MIGRATION.md")).unwrap();
    assert!(report.contains("skipped host dependency vcpkg-cmake"));
    assert!(report.contains("skipped unmappable or repeated dependency zlib"));
}

#[test]
fn static_python_calls_and_empty_projects_do_not_execute_foreign_code() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conanfile.py");
    fs::write(
        &path,
        r#"raise RuntimeError("do not execute")
class Demo(ConanFile):
    requires = (
        "fmt/11.1",
    )
    def requirements(self):
        self.requires("zlib/1.3.1")
        if self.settings.os == "Windows":
            self.requires("boost/1.80.0")
        self.requires(self.dynamic_reference)
"#,
    )
    .unwrap();
    run(Conan, &path, dir.path(), None, None, false).unwrap();
    let deps = Manifest::from_path(dir.path().join("dorn.toml"))
        .unwrap()
        .dependencies();
    assert_eq!(deps.len(), 2);
    assert!(deps.iter().any(|dep| dep.req.to_string() == "=11.1.0"));
    let report = fs::read_to_string(dir.path().join("MIGRATION.md")).unwrap();
    assert!(report.contains("line 9: review"));
    assert!(report.contains("line 10: review"));

    let empty = dir.path().join("vcpkg.json");
    fs::write(&empty, "{}").unwrap();
    let out = dir.path().join("empty");
    run(Vcpkg, &empty, &out, None, None, false).unwrap();
    assert!(
        !fs::read_to_string(out.join("dorn.toml"))
            .unwrap()
            .contains("[registries.")
    );
    assert!(
        Manifest::from_path(out.join("dorn.toml"))
            .unwrap()
            .dependencies()
            .is_empty()
    );
    assert!(
        run(Vcpkg, &empty, &out, None, None, false)
            .unwrap_err()
            .to_string()
            .contains("refusing to overwrite")
    );
    fs::write(&empty, "{").unwrap();
    assert!(run(Vcpkg, &empty, &out, None, None, false).is_err());
}

#[test]
fn normalizes_short_conan_project_and_recipe_versions() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("conanfile.py");
    fs::write(&input, "class Demo(ConanFile):\n    name = 'demo'\n    version = '1.0'\n    def layout(self):\n        cmake_layout(self)\n").unwrap();
    let project = dir.path().join("project");
    run(Conan, &input, &project, None, None, false).unwrap();
    assert!(
        fs::read_to_string(project.join("dorn.toml"))
            .unwrap()
            .contains("1.0.0")
    );
    fs::write(
        input.with_file_name("conandata.yml"),
        format!(
            "sources:\n  '1.0':\n    url: https://example.com/source.zip\n    sha256: '{}'\n",
            "0".repeat(64)
        ),
    )
    .unwrap();
    let recipe = dir.path().join("recipe");
    run(Conan, &input, &recipe, None, None, false).unwrap();
    assert!(
        fs::read_to_string(recipe.join("index-draft.toml"))
            .unwrap()
            .contains("1.0.0")
    );
}

#[test]
fn prefers_exact_conan_source_keys_over_normalized_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("conanfile.py");
    fs::write(&input, "class Demo(ConanFile):\n    name = 'demo'\n    def layout(self):\n        cmake_layout(self)\n").unwrap();
    fs::write(input.with_file_name("conandata.yml"), format!(
        "sources:\n  '1.0':\n    url: https://example.com/short.zip\n    sha256: '{}'\n  '1.0.0':\n    url: https://example.com/exact.zip\n    sha256: '{}'\n",
        "0".repeat(64), "1".repeat(64),
    )).unwrap();
    let out = dir.path().join("out");
    run(Conan, &input, &out, None, None, false).unwrap();
    let index = fs::read_to_string(out.join("index-draft.toml")).unwrap();
    assert!(!index.contains("short.zip"));
    assert!(index.contains("exact.zip"));
    assert!(
        fs::read_to_string(out.join("MIGRATION.md"))
            .unwrap()
            .contains("duplicate")
    );
}

#[test]
fn unverified_ports_emit_native_drafts_and_report_omissions() {
    let out = tempfile::tempdir().unwrap();
    for (ecosystem, input) in [(Conan, "conan-fmt"), (Vcpkg, "vcpkg-zlib")] {
        let dir = out.path().join(input);
        run(ecosystem, &fixture(input), &dir, None, None, false).unwrap();
        let text = fs::read_to_string(dir.join("index-draft.toml")).unwrap();
        let index = text.parse::<toml::Table>().unwrap();
        let entry = &index["version"].as_array().unwrap()[0];
        assert_eq!(entry["checksum-pending"].as_str(), Some("blake3"));
        assert_eq!(entry["build"]["backend"].as_str(), Some("cmake"));
        assert!(!dir.join("registry").exists());
        let report = fs::read_to_string(dir.join("MIGRATION.md")).unwrap();
        assert!(report.contains("partial") && report.contains("patches"));
        if input == "vcpkg-zlib" {
            assert_eq!(
                entry["build"]["options"]["cmake.ZLIB_BUILD_TESTING"].as_str(),
                Some("OFF")
            );
            assert_eq!(
                entry["archive"].as_str(),
                Some("https://github.com/madler/zlib/archive/v1.3.1.tar.gz")
            );
            assert!(report.contains("vcpkg_cmake_config_fixup"));
        }
    }
}

#[test]
fn translates_meson_distfiles_and_writes_skeleton_for_unknown_backends() {
    let out = tempfile::tempdir().unwrap();
    let native = out.path().join("native");
    run(Conan, &fixture("conan-zlib"), &native, None, None, false).unwrap();
    let skeleton = fs::read_to_string(native.join("recipe.toml"))
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    assert_eq!(skeleton["recipe"].as_integer(), Some(1));
    assert_eq!(skeleton["package"]["name"].as_str(), Some("madler/zlib"));
    assert!(skeleton["source"].get("checksum").is_none());

    let input = out.path().join("port");
    fs::create_dir(&input).unwrap();
    fs::write(
        input.join("vcpkg.json"),
        r#"{"name":"fmt","version":"11.1"}"#,
    )
    .unwrap();
    fs::write(
        input.join("portfile.cmake"),
        format!(
            r#"
vcpkg_download_distfile(ARCHIVE URLS https://example.org/fmt-11.1.tar.gz SHA512 {})
vcpkg_configure_meson(OPTIONS -Dtests=false)
"#,
            "0".repeat(128)
        ),
    )
    .unwrap();
    let meson = out.path().join("meson");
    run(Vcpkg, &input, &meson, None, None, false).unwrap();
    let draft = fs::read_to_string(meson.join("index-draft.toml"))
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    let entry = &draft["version"].as_array().unwrap()[0];
    assert_eq!(entry["version"].as_str(), Some("11.1.0"));
    assert_eq!(
        entry["archive"].as_str(),
        Some("https://example.org/fmt-11.1.tar.gz")
    );
    assert_eq!(entry["build"]["backend"].as_str(), Some("meson"));
    assert_eq!(
        entry["build"]["options"]["meson.tests"].as_str(),
        Some("false")
    );
}
