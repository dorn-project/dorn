use std::{fs, path::Path};

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageName};
use dorn_registry::{ForeignRegistry, LocalRegistry, Registry};
use sha2::{Digest as _, Sha256, Sha512};

use super::*;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// Seeds the adapter's pinned-archive cache so the test stays offline.
fn seed(cache: &Path, pin: &str, archive: &[u8]) {
    let dir = cache.join("foreign-archives");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(pin), archive).unwrap();
}

fn open(
    source: &str,
    index: &Path,
    cache: &Path,
    overlay: Option<LocalRegistry>,
    adapter: Box<dyn ForeignIndex>,
) -> ForeignRegistry {
    ForeignRegistry::open(
        source.parse().unwrap(),
        index.to_str().unwrap(),
        cache,
        true,
        overlay,
        adapter,
    )
    .unwrap()
}

const PORTFILE: &str = r#"
vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO owner/demo REF "v${VERSION}" SHA512 @SHA@)
vcpkg_cmake_configure(SOURCE_PATH "${SOURCE_PATH}" OPTIONS -DDEMO_TESTS=OFF)
vcpkg_cmake_install()
file(REMOVE_RECURSE "${CURRENT_PACKAGES_DIR}/debug/include")
vcpkg_cmake_config_fixup(CONFIG_PATH lib/cmake/${PORT})
vcpkg_install_copyright(FILE_LIST "${SOURCE_PATH}/LICENSE")
"#;

#[test]
fn vcpkg_filesystem_registry_lists_newest_static_port_revisions() {
    let root = tempfile::tempdir().unwrap();
    let archive = b"demo 1.0.0 source";
    let sha512 = format!("{:x}", Sha512::digest(archive));
    let portfile = PORTFILE.replace("@SHA@", &sha512);
    let manifest = |version: &str, port: u32| {
        format!(
            r#"{{"name":"demo","version-semver":"{version}","port-version":{port},
            "dependencies":[{{"name":"base","features":["core"]}},{{"name":"winonly","platform":"windows"}}]}}"#
        )
    };
    write(
        root.path(),
        &[
            (
                "versions/d-/demo.json",
                &format!(
                    r#"{{"versions":[
                    {{"version-semver":"1.0.0","port-version":0,"path":"$/ports/demo/old"}},
                    {{"version-semver":"1.0.0","port-version":1,"path":"$/ports/demo/new"}},
                    {{"version":"2.0.0","git-tree":"{}"}},
                    {{"version-date":"2024-01-01","path":"$/ports/demo/date"}},
                    {{"version-semver":"3.0.0","path":"$/ports/demo/three"}},
                    {{"version-semver":"4.0.0","path":"$/ports/demo/gone"}},
                    {{"version-semver":"5.0.0","path":"$/ports/demo/five"}},
                    {{"version-semver":"6.0.0","path":"$/ports/demo/six"}}]}}"#,
                    "a".repeat(40)
                ),
            ),
            ("ports/demo/old/vcpkg.json", &manifest("1.0.0", 0)),
            ("ports/demo/old/portfile.cmake", "unreadable("),
            ("ports/demo/new/vcpkg.json", &manifest("1.0.0", 1)),
            ("ports/demo/new/portfile.cmake", &portfile),
            ("ports/demo/three/vcpkg.json", &manifest("3.0.0", 0)),
            ("ports/demo/five/vcpkg.json", &manifest("5.0.0", 0)),
            ("ports/demo/six/vcpkg.json", &manifest("6.0.0", 0)),
            (
                "ports/demo/six/portfile.cmake",
                &portfile.replace("lib/cmake/${PORT}", "cmake"),
            ),
            (
                "ports/demo/five/portfile.cmake",
                &format!(
                    "vcpkg_download_distfile(ARCHIVE URLS http://example.org/demo-5.0.0.tar.gz SHA512 {sha512})\nvcpkg_cmake_configure(OPTIONS -DX=1)\nvcpkg_cmake_install()\n"
                ),
            ),
            (
                "ports/demo/three/portfile.cmake",
                &format!("if(VCPKG_TARGET_IS_WINDOWS)\nendif()\n{portfile}"),
            ),
        ],
    );
    let cache = tempfile::tempdir().unwrap();
    seed(cache.path(), &format!("sha512-{sha512}"), archive);
    let registry = open(
        "registry+vcpkg+https://ports.example/",
        root.path(),
        cache.path(),
        None,
        Box::new(VcpkgFilesystem),
    );
    let name: PackageName = "vcpkg/demo".parse().unwrap();
    let packages = registry.versions(&name).unwrap();
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].id.version.to_string(), "1.0.0+port.1");
    let package = &registry.package(&packages[0].id).unwrap();
    assert_eq!(package.checksum, Digest::of(archive));
    assert_eq!(
        package.download_url.as_deref(),
        Some("https://github.com/owner/demo/archive/v1.0.0.tar.gz")
    );
    assert_eq!(package.build.backend, "cmake");
    assert_eq!(package.build.options["cmake.DEMO_TESTS"], "OFF");
    assert!(!package.dependencies[0].default_features);
    assert!(package.dependencies[0].features.is_empty());
    let deps: Vec<_> = package
        .dependencies
        .iter()
        .map(|dep| {
            (
                dep.name.to_string(),
                dep.cfg.is_some(),
                dep.source == package.id.source,
            )
        })
        .collect();
    assert_eq!(
        deps,
        [
            ("vcpkg/base".into(), false, true),
            ("vcpkg/winonly".into(), true, true)
        ]
    );
    let unsupported = registry.unsupported(&name).unwrap();
    assert_eq!(unsupported.len(), 6, "{unsupported:?}");
    assert!(
        unsupported[5]
            .contains("6.0.0#0: review untranslated portfile command vcpkg_cmake_config_fixup"),
        "{unsupported:?}"
    );
    assert!(
        unsupported[4].contains("5.0.0#0: source must be an HTTPS URL"),
        "{unsupported:?}"
    );
    assert!(unsupported[0].contains("2024-01-01#0: vcpkg version scheme has no SemVer order"));
    assert!(unsupported[1].contains("2.0.0#0: git-tree entries"));
    assert!(unsupported[2].contains("3.0.0#0: review conditional"));
    assert!(unsupported[3].contains("4.0.0#0: missing ports/demo/gone/vcpkg.json"));

    let cas_dir = tempfile::tempdir().unwrap();
    let cas = LocalCas::open(cas_dir.path()).unwrap();
    registry
        .fetch_source(&package.id, &package.checksum, &cas)
        .unwrap();
    cas.verify(&package.checksum).unwrap();
    assert!(
        registry
            .versions(&"vcpkg/absent".parse().unwrap())
            .unwrap()
            .is_empty()
    );

    write(
        root.path(),
        &[("ports/demo/new/vcpkg.json", &manifest("1.0.1", 1))],
    );
    // An open registry keeps pinning the metadata it already listed.
    assert_eq!(registry.versions(&name).unwrap(), packages);
    assert_eq!(registry.package(&package.id).unwrap(), *package);
    let registry = open(
        "registry+vcpkg+https://ports.example/",
        root.path(),
        cache.path(),
        None,
        Box::new(VcpkgFilesystem),
    );
    assert!(registry.versions(&name).unwrap().is_empty());
    let unsupported = registry.unsupported(&name).unwrap().join("\n");
    assert!(unsupported.contains("does not match"), "{unsupported}");
}

const RECIPE: &str = r#"
from conan import ConanFile
from conan.tools.cmake import CMake, cmake_layout

class Demo(ConanFile):
    name = "demo"
    requires = "zlib/[>=1.2 <2]"

    def layout(self):
        cmake_layout(self)
"#;

#[test]
fn conancenter_layout_maps_static_recipes_and_takes_reviewed_overlays() {
    let root = tempfile::tempdir().unwrap();
    let archive = b"demo 1.0.0 source";
    let sha256 = format!("{:x}", Sha256::digest(archive));
    write(
        root.path(),
        &[
            (
                "recipes/demo/config.yml",
                "versions:\n  \"1.0.0\": {folder: all}\n  \"1.1.0\": {folder: all}\n  \"2.0\": {folder: imperative}\n  \"3.0.0\": {folder: script}\n  \"4.0.0\": {folder: copies}\n  \"5.0.0\": {folder: vars}\n  \"6.0.0\": {folder: srcdir}\n  \"7.0.0\": {folder: hook}\n  \"8.0.0\": {folder: defines}\n",
            ),
            ("recipes/demo/all/conanfile.py", RECIPE),
            (
                "recipes/demo/all/conandata.yml",
                &format!(
                    "sources:\n  \"1.0.0\":\n    url: [\"https://example.org/demo-1.0.0.tar.gz\", \"https://mirror.example/demo-1.0.0.tar.gz\"]\n    sha256: \"{sha256}\"\n  \"1.1.0\":\n    url: \"https://example.org/demo-1.1.0.tar.gz\"\n    sha256: \"{}\"\npatches:\n  \"1.1.0\":\n    - patch_file: fix.patch\n",
                    "0".repeat(64)
                ),
            ),
            (
                "recipes/demo/imperative/conanfile.py",
                &format!(
                    "{RECIPE}\n    def generate(self):\n        tc.variables.update({{\"X\": 1}})\n"
                ),
            ),
            ("recipes/demo/imperative/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/script/conanfile.py",
                &format!(
                    "{RECIPE}\n    def build(self):\n        CMake(self).configure(build_script_folder=\"src\")\n"
                ),
            ),
            ("recipes/demo/script/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/copies/conanfile.py",
                &format!(
                    "{RECIPE}\n    def package(self):\n        copy(self, \"LICENSE\", self.source_folder, os.path.join(self.package_folder, \"licenses\"))\n        copy(self, \"*.h\", self.source_folder, self.package_folder)\n"
                ),
            ),
            ("recipes/demo/copies/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/srcdir/conanfile.py",
                &RECIPE.replace(
                    "cmake_layout(self)",
                    "cmake_layout(self, src_folder=\"src\")",
                ),
            ),
            ("recipes/demo/srcdir/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/hook/conanfile.py",
                &format!(
                    "{RECIPE}\n    def source (self):\n        get(self, **self.conan_data[\"sources\"][self.version])\n"
                ),
            ),
            ("recipes/demo/hook/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/defines/conanfile.py",
                &format!(
                    "{RECIPE}\n    def generate(self):\n        tc.preprocessor_definitions[\"X\"] = \"1\"\n"
                ),
            ),
            ("recipes/demo/defines/conandata.yml", "sources: {}\n"),
            (
                "recipes/demo/vars/conanfile.py",
                &format!(
                    "{RECIPE}\n    def build(self):\n        CMake(self).configure(variables = {{\"X\": \"1\"}})\n"
                ),
            ),
            ("recipes/demo/vars/conandata.yml", "sources: {}\n"),
        ],
    );
    let overlay = root.path().join("overlay");
    let patched = b"reviewed demo 1.1.0";
    write(
        &overlay,
        &[
            (
                "config.toml",
                "index = 1\nprotocol = 'dorn'\nurl = 'https://overlay.example/'\n",
            ),
            (
                "index/conan/demo.toml",
                &format!(
                    "[[version]]\nversion = '1.1.0'\nchecksum = '{0}'\narchive = 'demo.tar.gz'\n[[version]]\nversion = '1.2.0'\nchecksum = '{0}'\narchive = 'demo.tar.gz'\nyanked = true\n",
                    Digest::of(patched)
                ),
            ),
            ("demo.tar.gz", std::str::from_utf8(patched).unwrap()),
        ],
    );
    let cache = tempfile::tempdir().unwrap();
    seed(cache.path(), &format!("sha256-{sha256}"), archive);
    let name: PackageName = "conan/demo".parse().unwrap();
    let source = "registry+conan+https://center.example/";
    let upstream = open(
        source,
        root.path(),
        cache.path(),
        None,
        Box::new(ConanCenter),
    );
    let packages = upstream.versions(&name).unwrap();
    assert_eq!(packages.len(), 1);
    let package = &upstream.package(&packages[0].id).unwrap();
    assert_eq!(package.id.version.to_string(), "1.0.0");
    assert_eq!(package.checksum, Digest::of(archive));
    assert_eq!(package.sha256.as_deref(), Some(sha256.as_str()));
    assert_eq!(package.build.backend, "cmake");
    assert_eq!(package.dependencies[0].name.to_string(), "conan/zlib");
    assert_eq!(package.dependencies[0].req.to_string(), ">=1.2.0, <2.0.0");
    assert_eq!(package.dependencies[0].source, package.id.source);
    assert_eq!(
        upstream.unsupported(&name).unwrap(),
        [
            "conan/demo 1.1.0: conandata.yml patches are not applied",
            "conan/demo 2.0: conanfile.py generate() uses untranslated `tc.variables.update({\"X\":1})`",
            "conan/demo 3.0.0: conanfile.py build() uses untranslated `CMake(self).configure(build_script_folder=\"src\")`",
            "conan/demo 4.0.0: conanfile.py package() uses untranslated `copy(self,\"*.h\",self.source_folder,self.package_folder)`",
            "conan/demo 5.0.0: conanfile.py build() uses untranslated `CMake(self).configure(variables={\"X\":\"1\"})`",
            "conan/demo 6.0.0: conanfile.py layout() uses untranslated `cmake_layout(self,src_folder=\"src\")`",
            "conan/demo 7.0.0: conanfile.py source() uses untranslated `get(self,**self.conan_data[\"sources\"][self.version])`",
            "conan/demo 8.0.0: conanfile.py generate() uses untranslated `tc.preprocessor_definitions[\"X\"]=\"1\"`",
        ]
    );

    let reviewed = open(
        source,
        root.path(),
        cache.path(),
        Some(LocalRegistry::open(&overlay).unwrap()),
        Box::new(ConanCenter),
    );
    let versions: Vec<_> = reviewed
        .versions(&name)
        .unwrap()
        .into_iter()
        .map(|summary| {
            let summary = reviewed.package(&summary.id).unwrap();
            (summary.id.version.to_string(), summary.checksum)
        })
        .collect();
    assert_eq!(
        versions,
        [
            ("1.0.0".into(), Digest::of(archive)),
            ("1.1.0".into(), Digest::of(patched))
        ]
    );
    // Yanked overlay releases are not listed but still serve existing locks.
    let mut yanked = packages[0].id.clone();
    yanked.version = "1.2.0".parse().unwrap();
    assert_eq!(
        reviewed.package(&yanked).unwrap().checksum,
        Digest::of(patched)
    );
}

#[test]
fn missing_ports_and_unreadable_metadata_are_reported() {
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let conan = open(
        "registry+conan+https://center.example/",
        root.path(),
        cache.path(),
        None,
        Box::new(ConanCenter),
    );
    assert!(
        conan
            .versions(&"conan/none".parse().unwrap())
            .unwrap()
            .is_empty()
    );
    write(root.path(), &[("recipes/bad/config.yml", "versions: [")]);
    assert!(conan.versions(&"conan/bad".parse().unwrap()).is_err());
    let sha = "a".repeat(64);
    write(
        root.path(),
        &[
            (
                "recipes/gone/config.yml",
                "versions:\n  \"1.0.0\": {folder: all}\n  \"1.1\": {folder: ok}\n  \"1.1.0\": {folder: ok}\n",
            ),
            (
                "recipes/gone/ok/conanfile.py",
                &RECIPE.replace("\"demo\"", "\"gone\""),
            ),
            (
                "recipes/gone/ok/conandata.yml",
                &format!(
                    "sources:\n  \"1.1\":\n    url: https://example.org/a.tar.gz\n    sha256: {sha}\n  \"1.1.0\":\n    url: https://example.org/b.tar.gz\n    sha256: {sha}\n"
                ),
            ),
        ],
    );
    let gone: PackageName = "conan/gone".parse().unwrap();
    // A broken folder and a duplicate spelling do not hide the remaining release.
    let packages = conan.versions(&gone).unwrap();
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].id.version.to_string(), "1.1.0");
    assert_eq!(
        packages[0].download_url.as_deref(),
        Some("https://example.org/a.tar.gz")
    );
    assert_eq!(
        conan.unsupported(&gone).unwrap(),
        [
            "conan/gone 1.0.0: missing recipes/gone/all/conanfile.py",
            "conan/gone 1.1.0: duplicates version 1.1",
        ]
    );
}
