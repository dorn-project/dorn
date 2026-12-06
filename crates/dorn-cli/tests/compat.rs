use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

use dorn_core::{Digest, Target};
use dorn_index::{
    Backend, Build, ConversionStatus, Dependency, FORMAT_VERSION, INDEX_PATH, MANIFEST_PATH,
    Manifest, Metadata, PackageIndex, Provenance, Release as IndexRelease, SIGNATURES_PATH,
    Signatures, SourcePin, package_index_path,
};
use dorn_lockfile::Lockfile;
use sha2::{Digest as _, Sha256};

struct Release {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    sha256: &'static str,
    backend: &'static str,
    options: &'static str,
    recipe: &'static str,
    dependencies: &'static [&'static Release],
}

fn success(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|err| panic!("{command:?}: {err}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    output
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn index(registry: &Path, release: &Release) {
    let metadata = registry.join(format!("index/{}.toml", release.name));
    if metadata.is_file() {
        return;
    }
    let upstream = download(release);
    let cmake_patch = match release.name {
        // The MSVC build of zstd names its static archive zstd_static.lib.
        name if cfg!(windows) && name == LIBARCHIVE.name => Some((
            "FIND_LIBRARY(ZSTD_LIBRARY NAMES zstd libzstd ",
            "FIND_LIBRARY(ZSTD_LIBRARY NAMES zstd_static zstd libzstd ",
            1,
        )),
        _ => None,
    };
    let repack = !release.recipe.is_empty() || release.name == ZSTD.name || cmake_patch.is_some();
    let archive = if repack {
        fixture_archive(release, &upstream, cmake_patch)
    } else {
        upstream
    };
    let digest = Digest::of(&archive);
    let file = format!("archives/{}.tar.gz", release.name);
    write(&registry.join(&file), archive);
    let mut entry = format!(
        "[[version]]\nversion = {:?}\nchecksum = \"{digest}\"\narchive = {file:?}\nbuild = {{ backend = {:?}, options = {{ {} }} }}\n",
        release.version, release.backend, release.options
    );
    if !repack {
        entry.push_str(&format!("sha256 = {:?}\n", release.sha256));
    }
    for dependency in release.dependencies {
        index(registry, dependency);
        entry.push_str(&format!(
            "[[version.dependency]]\nname = {:?}\nreq = \"={}\"\n",
            dependency.name, dependency.version,
        ));
    }
    write(&metadata, entry);
}

fn download(release: &Release) -> Vec<u8> {
    let upstream = success(Command::new("curl").args([
        "-fsSL",
        "--retry",
        "2",
        "--max-time",
        "120",
        release.url,
    ]))
    .stdout;
    assert_eq!(
        format!("{:x}", Sha256::digest(&upstream)),
        release.sha256,
        "{}",
        release.url
    );
    upstream
}

fn fixture_archive(
    release: &Release,
    upstream: &[u8],
    cmake_patch: Option<(&str, &str, usize)>,
) -> Vec<u8> {
    let mut source = tar::Archive::new(flate2::read::GzDecoder::new(upstream));
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    let mut entries = source
        .entries()
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| !entry.header().entry_type().is_pax_global_extensions());
    let first = entries.next().unwrap();
    let root = first
        .path()
        .unwrap()
        .components()
        .next()
        .unwrap()
        .as_os_str()
        .to_owned();
    for mut entry in std::iter::once(first).chain(entries) {
        let path = entry.path().unwrap().into_owned();
        assert!(path.starts_with(&root) && path != Path::new(&root).join("recipe.toml"));
        let mut header = entry.header().clone();
        if let Some((from, to, count)) =
            cmake_patch.filter(|_| path == Path::new(&root).join("CMakeLists.txt"))
        {
            let mut cmake = String::new();
            entry.read_to_string(&mut cmake).unwrap();
            assert_eq!(cmake.matches(from).count(), count);
            let cmake = cmake.replace(from, to);
            header.set_size(cmake.len() as u64);
            archive
                .append_data(&mut header, path, cmake.as_bytes())
                .unwrap();
        } else {
            archive.append_data(&mut header, path, &mut entry).unwrap();
        }
    }
    let extra = if release.name == ZSTD.name {
        Some(("CMakeLists.txt", "cmake_minimum_required(VERSION 3.24)\nproject(zstd_fixture C CXX ASM)\nadd_subdirectory(build/cmake)\n".to_owned()))
    } else if !release.recipe.is_empty() {
        Some((
            "recipe.toml",
            format!(
                "recipe = 1\n[package]\nname = {:?}\nversion = {:?}\n[source]\nurl = {:?}\nchecksum = \"{}\"\n{}",
                release.name,
                release.version,
                release.url,
                Digest::of(upstream),
                release.recipe
            ),
        ))
    } else {
        None
    };
    if let Some((name, text)) = extra {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(text.len() as u64);
        archive
            .append_data(&mut header, Path::new(&root).join(name), text.as_bytes())
            .unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

fn local_registry(registry: &Path) {
    write(
        &registry.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://compat.fixture.invalid/'\n",
    );
}

fn dorn(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dorn"));
    command.current_dir(root).args(["--cache-dir", "cache"]);
    command
}

fn install(root: &Path, release: &Release) {
    let registry = root.join("registry");
    local_registry(&registry);
    index(&registry, release);
    write(
        &root.join("dorn.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{}']\n[registries]\nfixture = {{ url = 'registry' }}\n[dependencies]\n{:?} = {{ registry = 'fixture', version = \"={}\" }}\n",
            Target::host(),
            release.name,
            release.version,
        ),
    );
    let mut command = dorn(root);
    #[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
    if [OPENSSL.name, ICU.name].contains(&release.name) {
        command.arg("--allow-unsandboxed");
    }
    let output = success(
        command
            .args(["--offline", "install", "--prefix"])
            .arg(root.join("prefix")),
    );
    let output = String::from_utf8(output.stdout).unwrap();
    for installed in std::iter::once(release).chain(release.dependencies.iter().copied()) {
        assert!(
            output.contains(&format!(
                "installed {} {} -> ",
                installed.name, installed.version
            )),
            "{output}"
        );
    }
}

fn consume(root: &Path, language: &str, link: &str, source: &str) {
    let extension = if language == "C" { "c" } else { "cc" };
    write(&root.join(format!("main.{extension}")), source);
    write(
        &root.join("CMakeLists.txt"),
        format!(
            r#"
cmake_minimum_required(VERSION 3.24)
project(compat_consumer LANGUAGES {language})
set(CMAKE_C_STANDARD 11)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_PREFIX_PATH "${{CMAKE_CURRENT_SOURCE_DIR}}/prefix")
function(archive var)
  set(CMAKE_FIND_LIBRARY_SUFFIXES "${{CMAKE_STATIC_LIBRARY_SUFFIX}}")
  find_library(${{var}} NAMES ${{ARGN}} PATHS "${{CMAKE_PREFIX_PATH}}"
    PATH_SUFFIXES lib lib64 NO_DEFAULT_PATH REQUIRED)
  set(${{var}} "${{${{var}}}}" PARENT_SCOPE)
endfunction()
add_executable(consumer main.{extension})
target_include_directories(consumer PRIVATE "${{CMAKE_PREFIX_PATH}}/include")
{link}
enable_testing()
add_test(NAME consumer COMMAND consumer)
"#
        ),
    );
    success(Command::new("cmake").current_dir(root).args([
        "-S",
        ".",
        "-B",
        "consumer",
        "-G",
        "Ninja",
        "-DCMAKE_BUILD_TYPE=Release",
    ]));
    success(
        Command::new("cmake")
            .current_dir(root)
            .args(["--build", "consumer"]),
    );
    success(Command::new("ctest").current_dir(root).args([
        "--test-dir",
        "consumer",
        "--output-on-failure",
    ]));
}

fn consumer_project(
    name: &str,
    dependencies: &[&Release],
    files: &[(&str, &str)],
    input: &str,
    expected: &str,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let registry = root.join("registry");
    let project = root.join("project");
    local_registry(&registry);
    let mut manifest = format!(
        "[package]\nname = 'compat/{name}'\nversion = '1.0.0'\n[build]\nbackend = 'cmake'\n[registries.fixture]\nurl = 'https://compat.fixture.invalid/'\n[dependencies]\n"
    );
    for release in dependencies {
        index(&registry, release);
        manifest.push_str(&format!(
            "{:?} = {{ registry = 'fixture', version = '={}' }}\n",
            release.name, release.version
        ));
    }
    write(&project.join("dorn.toml"), manifest);
    for (file, contents) in files {
        write(&project.join(file), contents);
    }
    success(
        dorn(&project)
            .args(["publish", "--registry"])
            .arg(&registry),
    );
    write(
        &root.join("dorn.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{}']\n[registries.fixture]\nurl = 'registry'\n[dependencies]\n'compat/{name}' = {{ registry = 'fixture', version = '=1.0.0' }}\n",
            Target::host()
        ),
    );
    success(dorn(root).args(["--offline", "lock"]));
    let built = success(dorn(root).args(["--offline", "build"]));
    assert!(String::from_utf8_lossy(&built.stdout).contains(&format!("built compat/{name} ")));
    success(
        dorn(root)
            .args(["--offline", "install", "--prefix"])
            .arg(root.join("prefix")),
    );
    write(&root.join("input"), input);
    let output = success(
        Command::new(
            root.join("prefix/bin")
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .arg(root.join("input")),
    );
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.lines().eq(expected.lines()), "{output}");
}

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn json_records_cli() {
    consumer_project(
        "json-records",
        &[&JSON, &SQLITE, &FMT],
        &[
            (
                "CMakeLists.txt",
                include_str!("fixtures/compat/json-records/CMakeLists.txt"),
            ),
            (
                "main.cc",
                include_str!("fixtures/compat/json-records/main.cc"),
            ),
        ],
        r#"[{"team":"red","points":2},{"team":"blue","points":3},{"team":"red","points":5}]"#,
        "blue: 3\nred: 7",
    );
}

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn yaml_log_filter_cli() {
    consumer_project(
        "yaml-log-filter",
        &[&YAML_CPP, &SPDLOG, &PCRE2],
        &[
            (
                "CMakeLists.txt",
                include_str!("fixtures/compat/yaml-log-filter/CMakeLists.txt"),
            ),
            (
                "main.cc",
                include_str!("fixtures/compat/yaml-log-filter/main.cc"),
            ),
        ],
        "pattern: '^ERROR: (.*)$'\nlines:\n  - 'INFO: started'\n  - 'ERROR: disk full'\n  - 'ERROR: retry failed'\n",
        "disk full\nretry failed",
    );
}

fn install_json(root: &Path, registry: &str, package: &str, offline: bool) {
    write(
        &root.join("dorn.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{}']\n[registries.fixture]\n{registry}\n[dependencies]\n{package:?} = {{ registry = 'fixture', version = '=3.12.0' }}\n",
            Target::host()
        ),
    );
    let mut command = dorn(root);
    if offline {
        command.arg("--offline");
    }
    let installed = success(
        command
            .args(["install", "--prefix"])
            .arg(root.join("prefix")),
    );
    assert!(
        String::from_utf8_lossy(&installed.stdout).contains(&format!("installed {package} 3.12.0"))
    );
    consume(root, "CXX", JSON_LINK, JSON_SOURCE);
}

#[test]
#[ignore = "reads a pinned sparse HTTPS index and downloads upstream sources"]
fn sparse_https_json() {
    let temp = tempfile::tempdir().unwrap();
    install_json(
        temp.path(),
        "url = 'https://compat-sparse.fixture.invalid/'\nindex = 'https://raw.githubusercontent.com/dorn-project/dorn/3a0b9e1e85b06ca01f5ed1b8d431fbcbccc79d50e625c4be3f6842e94985175e/crates/dorn-cli/tests/fixtures/compat/sparse/'",
        JSON.name,
        false,
    );
}

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn native_git_registry() {
    const REGISTRY: &str = "https://compat.fixture.invalid/registry";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let registry = root.join("registry");
    fs::create_dir(&registry).unwrap();
    let git = |args: &[&str]| {
        success(
            Command::new("git")
                .current_dir(&registry)
                .args([
                    "-c",
                    "user.name=Dorn Compat",
                    "-c",
                    "user.email=compat@example.test",
                ])
                .args(args),
        )
    };
    git(&["init", "--quiet", "--object-format=sha256", "-b", "main"]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut manifest = Manifest {
        schema: FORMAT_VERSION,
        registry: REGISTRY.into(),
        sequence: 1,
        issued_at: now - 60,
        expires_at: now + 3600,
        packages: Default::default(),
    };
    for release in [&FMT, &SPDLOG, &JSON] {
        let name = release.name.parse().unwrap();
        let options: toml::Table =
            toml::from_str(&format!("options = {{ {} }}", release.options)).unwrap();
        let index = PackageIndex {
            schema: FORMAT_VERSION,
            name,
            versions: vec![IndexRelease {
                version: release.version.parse().unwrap(),
                yanked: false,
                metadata: Metadata {
                    license: "MIT".into(),
                    homepage: None,
                    language: Some("c++".into()),
                },
                source: SourcePin {
                    url: release.url.into(),
                    blake3: Digest::of(&download(release)),
                    sha256: Some(release.sha256.into()),
                    sha512: None,
                    strip_components: 1,
                },
                dependencies: release
                    .dependencies
                    .iter()
                    .map(|dep| Dependency {
                        name: dep.name.parse().unwrap(),
                        source: None,
                        req: format!("={}", dep.version).parse().unwrap(),
                        cfg: None,
                        features: Vec::new(),
                        optional: false,
                        default_features: true,
                    })
                    .collect(),
                features: Default::default(),
                build: Build {
                    backend: Backend::Cmake,
                    options: options["options"].clone().try_into().unwrap(),
                    recipe: None,
                    patches: Vec::new(),
                },
                provenance: Provenance {
                    ecosystem: "dorn".into(),
                    upstream_url: None,
                    upstream_ref: None,
                    upstream_revision: None,
                    importer_version: None,
                    status: ConversionStatus::Native,
                },
            }],
        };
        write(
            &registry.join(package_index_path(&index.name)),
            index.canonical_bytes().unwrap(),
        );
        manifest
            .packages
            .insert(index.name.clone(), index.digest().unwrap());
    }
    let publish = |manifest: &Manifest| {
        write(
            &registry.join(MANIFEST_PATH),
            manifest.canonical_bytes().unwrap(),
        );
        write(
            &registry.join(SIGNATURES_PATH),
            Signatures::sign(manifest, &[[42; 32]])
                .unwrap()
                .canonical_bytes()
                .unwrap(),
        );
        git(&["add", "--", INDEX_PATH]);
        git(&["commit", "--quiet", "-m", "publish registry snapshot"]);
        String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let first = publish(&manifest);
    let location = url::Url::from_directory_path(&registry).unwrap();
    write(
        &root.join("dorn.toml"),
        format!(
            r#"[package]
name = "consumer"
version = "1.0.0"
targets = ["{}"]
[registries.fixture]
protocol = "git"
url = "{REGISTRY}"
index = "{location}"
trusted-keys = ["ed25519:GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE="]
[dependencies]
{:?} = {{ registry = "fixture", version = "={}" }}
{:?} = {{ registry = "fixture", version = "={}" }}
"#,
            Target::host(),
            SPDLOG.name,
            SPDLOG.version,
            JSON.name,
            JSON.version,
        ),
    );
    success(dorn(root).arg("lock"));
    let lock_path = root.join("dorn.lock");
    let locked = fs::read_to_string(&lock_path).unwrap();
    let lock = Lockfile::from_str(&locked).unwrap();
    assert_eq!(lock.registries.len(), 1);
    assert_eq!(lock.registries[0].revision, first);
    let spdlog_name = SPDLOG.name.parse().unwrap();
    let fmt_name = FMT.name.parse().unwrap();
    let spdlog = lock
        .packages
        .iter()
        .find(|p| p.name == spdlog_name)
        .unwrap();
    assert!(spdlog.dependencies.iter().any(|dep| dep.name == fmt_name));
    success(dorn(root).arg("build"));
    let prefix = root.join("prefix");
    success(dorn(root).args(["install", "--prefix"]).arg(&prefix));

    manifest.sequence += 1;
    manifest.packages.remove(&spdlog_name).unwrap();
    fs::remove_file(registry.join(package_index_path(&spdlog_name))).unwrap();
    assert_ne!(publish(&manifest), first);
    success(dorn(root).args(["lock", "--locked"]));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), locked);

    fs::rename(&registry, root.join("registry-unavailable")).unwrap();
    fs::remove_dir_all(&prefix).unwrap();
    success(dorn(root).args(["--offline", "lock", "--locked"]));
    success(
        dorn(root)
            .args(["--offline", "install", "--prefix"])
            .arg(&prefix),
    );
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), locked);
    consume(
        root,
        "CXX",
        &format!(
            r#"{JSON_LINK}
find_package(fmt CONFIG REQUIRED PATHS "${{CMAKE_PREFIX_PATH}}" NO_DEFAULT_PATH)
find_package(spdlog CONFIG REQUIRED PATHS "${{CMAKE_PREFIX_PATH}}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE spdlog::spdlog)
"#
        ),
        r#"
#include <nlohmann/json.hpp>
#include <spdlog/spdlog.h>
int main() {
    int answer = nlohmann::json::parse(R"({"answer":42})").at("answer");
    spdlog::info("answer={}", answer);
    return answer != 42;
}
"#,
    );
}

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn conan_json() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("conan/recipes/nlohmann_json");
    write(
        &folder.join("config.yml"),
        "versions:\n  '3.12.0': {folder: all}\n",
    );
    write(
        &folder.join("all/conandata.yml"),
        format!(
            "sources:\n  '3.12.0':\n    url: 'https://github.com/nlohmann/json/archive/v3.12.0.tar.gz'\n    sha256: '{}'\n",
            JSON.sha256
        ),
    );
    write(
        &folder.join("all/conanfile.py"),
        "from conan import ConanFile\nfrom conan.tools.cmake import cmake_layout\n\nclass Json(ConanFile):\n    name = 'nlohmann_json'\n\n    def layout(self):\n        cmake_layout(self)\n",
    );
    let archive = download(&JSON);
    write(
        &root.join(format!(
            "cache/registry/foreign-archives/sha256-{}",
            JSON.sha256
        )),
        archive,
    );
    install_json(
        root,
        "protocol = 'conan'\nurl = 'https://conan.fixture.invalid/'\nindex = 'conan'",
        "conan/nlohmann_json",
        true,
    );
}

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn vcpkg_json() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = download(&JSON);
    let sha512 = format!("{:x}", sha2::Sha512::digest(&archive));
    write(
        &root.join("vcpkg/versions/n-/nlohmann-json.json"),
        r#"{"versions":[{"version-semver":"3.12.0","path":"$/ports/nlohmann-json"}]}"#,
    );
    let folder = root.join("vcpkg/ports/nlohmann-json");
    write(
        &folder.join("vcpkg.json"),
        r#"{"name":"nlohmann-json","version-semver":"3.12.0"}"#,
    );
    write(
        &folder.join("portfile.cmake"),
        "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO nlohmann/json REF v3.12.0 SHA512 6cc1e86261f8fac21cc17a33da3b6b3c3cd5c116755651642af3c9e99bb3538fd42c1bd50397a77c8fb6821bc62d90e6b91bcdde77a78f58f2416c62fc53b97d)\nvcpkg_cmake_configure(SOURCE_PATH \"${SOURCE_PATH}\" OPTIONS -DJSON_BuildTests=OFF)\nvcpkg_cmake_install()\n",
    );
    write(
        &root.join(format!("cache/registry/foreign-archives/sha512-{sha512}")),
        archive,
    );
    install_json(
        root,
        "protocol = 'vcpkg'\nurl = 'https://vcpkg.fixture.invalid/'\nindex = 'vcpkg'",
        "vcpkg/nlohmann-json",
        true,
    );
}

macro_rules! package {
    ($name:ident, $id:literal, $version:literal, $url:expr, $sha256:literal,
        $backend:expr, $options:expr, $recipe:expr, $deps:expr) => {
        const $name: Release = Release {
            name: $id,
            version: $version,
            url: $url,
            sha256: $sha256,
            backend: $backend,
            options: $options,
            recipe: $recipe,
            dependencies: $deps,
        };
    };
}

macro_rules! consumer {
    ($(#[$attr:meta])* $test:ident, $release:ident, $language:literal, $link:literal, $source:literal) => {
        $(#[$attr])*
        #[test]
        #[ignore = "downloads pinned upstream sources and needs a native toolchain"]
        fn $test() {
            let temp = tempfile::tempdir().unwrap();
            install(temp.path(), &$release);
            consume(temp.path(), $language, $link, $source);
        }
    };
}

#[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
package!(
    LZ4_MSBUILD,
    "lz4/lz4",
    "1.10.0",
    "https://codeload.github.com/lz4/lz4/tar.gz/refs/tags/v1.10.0",
    "537512904744b35e232912055ccf8ec66d768639ff3abe5788d90d792ec5f48b",
    "msbuild",
    r#""msbuild.project" = "build/VS2022/liblz4/liblz4.vcxproj", "msbuild.artifact.lib/liblz4_static.lib" = "liblz4_static.lib", "msbuild.header.include/lz4.h" = "lib/lz4.h""#,
    "",
    &[]
);
consumer!(
    #[cfg(all(windows, target_arch = "x86_64", target_env = "msvc"))]
    lz4_msbuild,
    LZ4_MSBUILD,
    "C",
    r#"
archive(lz4 liblz4_static)
target_link_libraries(consumer PRIVATE ${lz4})
"#,
    r#"
#include <lz4.h>
#include <string.h>
int main(void) {
    char encoded[LZ4_COMPRESSBOUND(4)], decoded[4];
    int size = LZ4_compress_default("dorn", encoded, 4, sizeof encoded);
    return size <= 0 || LZ4_decompress_safe(encoded, decoded, size, sizeof decoded) != 4
        || memcmp(decoded, "dorn", 4) != 0;
}
"#
);

package!(
    ZLIB,
    "madler/zlib",
    "1.3.1",
    // The fossils URL can return an HTML challenge instead of the archive.
    "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz",
    "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
    "cmake",
    r#""cmake.ZLIB_BUILD_EXAMPLES" = "OFF""#,
    "",
    &[]
);
consumer!(
    zlib,
    ZLIB,
    "C",
    r#"
archive(zlib zlibstatic z)
if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  cmake_path(GET zlib PARENT_PATH libdir)
  file(READ_SYMLINK "${libdir}/libz.so" soname)
  file(READ_SYMLINK "${libdir}/${soname}" versioned)
  if(NOT soname STREQUAL "libz.so.1" OR NOT versioned STREQUAL "libz.so.1.3.1")
    message(FATAL_ERROR "The upstream zlib symlink chain was not preserved")
  endif()
endif()
target_link_libraries(consumer PRIVATE ${zlib})
"#,
    r#"
#include <string.h>
#include <zlib.h>
int main(void) { return strcmp(zlibVersion(), "1.3.1") != 0; }
"#
);

package!(
    FMT,
    "fmtlib/fmt",
    "11.2.0",
    "https://codeload.github.com/fmtlib/fmt/tar.gz/refs/tags/11.2.0",
    "bc23066d87ab3168f27cef3e97d545fa63314f5c79df5ea444d41d56f962c6af",
    "cmake",
    r#""cmake.FMT_TEST" = "OFF""#,
    "",
    &[]
);
consumer!(
    fmt,
    FMT,
    "CXX",
    r#"
find_package(fmt CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE fmt::fmt)
"#,
    r#"
#include <fmt/format.h>
int main() { return fmt::format("hex={:x}", 42) != "hex=2a"; }
"#
);

package!(
    SPDLOG,
    "gabime/spdlog",
    "1.15.3",
    "https://codeload.github.com/gabime/spdlog/tar.gz/refs/tags/v1.15.3",
    "15a04e69c222eb6c01094b5c7ff8a249b36bb22788d72519646fb85feb267e67",
    "cmake",
    r#""cmake.SPDLOG_BUILD_EXAMPLE" = "OFF", "cmake.SPDLOG_FMT_EXTERNAL" = "ON""#,
    "",
    &[&FMT]
);
consumer!(
    spdlog,
    SPDLOG,
    "CXX",
    r#"
find_package(fmt CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
find_package(spdlog CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE spdlog::spdlog)
"#,
    r#"
#include <sstream>
#include <spdlog/logger.h>
#include <spdlog/sinks/ostream_sink.h>
int main() {
    std::ostringstream output;
    spdlog::logger logger("consumer", std::make_shared<spdlog::sinks::ostream_sink_st>(output));
    logger.set_pattern("%v");
    logger.info("answer={}", 42);
    return output.str().find("answer=42") != 0;
}
"#
);

package!(
    JSON,
    "nlohmann/json",
    "3.12.0",
    "https://codeload.github.com/nlohmann/json/tar.gz/refs/tags/v3.12.0",
    "4b92eb0c06d10683f7447ce9406cb97cd4b453be18d7279320f7b2f025c10187",
    "cmake",
    r#""cmake.JSON_BuildTests" = "OFF""#,
    "",
    &[]
);
const JSON_LINK: &str = r#"
find_package(nlohmann_json CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE nlohmann_json::nlohmann_json)
"#;
const JSON_SOURCE: &str = r#"
#include <nlohmann/json.hpp>
int main() { return nlohmann::json::parse(R"({"answer":42})").at("answer") != 42; }
"#;

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn nlohmann_json() {
    let temp = tempfile::tempdir().unwrap();
    install(temp.path(), &JSON);
    consume(temp.path(), "CXX", JSON_LINK, JSON_SOURCE);
}

package!(
    CATCH2,
    "catchorg/catch2",
    "3.8.1",
    "https://codeload.github.com/catchorg/Catch2/tar.gz/refs/tags/v3.8.1",
    "18b3f70ac80fccc340d8c6ff0f339b2ae64944782f8d2fca2bd705cf47cadb79",
    "cmake",
    r#""cmake.CATCH_BUILD_TESTING" = "OFF""#,
    "",
    &[]
);
consumer!(
    catch2,
    CATCH2,
    "CXX",
    r#"
find_package(Catch2 CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE Catch2::Catch2WithMain)
"#,
    r#"
#include <catch2/catch_test_macros.hpp>
TEST_CASE("installed Catch2") { REQUIRE(2 + 3 == 5); }
"#
);

package!(
    GOOGLETEST,
    "google/googletest",
    "1.17.0",
    "https://codeload.github.com/google/googletest/tar.gz/refs/tags/v1.17.0",
    "65fab701d9829d38cb77c14acdc431d2108bfdbf8979e40eb8ae567edf10b27c",
    "cmake",
    r#""cmake.BUILD_GMOCK" = "OFF", "cmake.gtest_force_shared_crt" = "ON""#,
    "",
    &[]
);
consumer!(
    googletest,
    GOOGLETEST,
    "CXX",
    r#"
find_package(GTest CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE GTest::gtest_main)
"#,
    r#"
#include <gtest/gtest.h>
TEST(InstalledGTest, RunsTest) { EXPECT_EQ(2 + 3, 5); }
"#
);

package!(
    LIBPNG,
    "pnggroup/libpng",
    "1.6.47",
    "https://codeload.github.com/pnggroup/libpng/tar.gz/refs/tags/v1.6.47",
    "631a4c58ea6c10c81f160c4b21fa8495b715d251698ebc2552077e8450f30454",
    "cmake",
    r#""cmake.PNG_SHARED" = "OFF", "cmake.PNG_FRAMEWORK" = "OFF", "cmake.PNG_TESTS" = "OFF", "cmake.PNG_TOOLS" = "OFF", "cmake.ZLIB_USE_STATIC_LIBS" = "ON""#,
    "",
    &[&ZLIB]
);
consumer!(
    libpng,
    LIBPNG,
    "C",
    r#"
archive(png png16_static libpng16_static png16)
archive(zlib zlibstatic z)
target_link_libraries(consumer PRIVATE ${png} ${zlib})
if(UNIX)
  target_link_libraries(consumer PRIVATE m)
endif()
"#,
    r#"
#include <png.h>
int main(void) {
    png_structp png = png_create_write_struct(PNG_LIBPNG_VER_STRING, 0, 0, 0);
    if (!png) return 1;
    png_destroy_write_struct(&png, 0);
    return png_access_version_number() != 10647;
}
"#
);

package!(
    SQLITE,
    "sqlite/sqlite",
    "3.49.1",
    "https://www.sqlite.org/2025/sqlite-autoconf-3490100.tar.gz",
    "106642d8ccb36c5f7323b64e4152e9b719f7c0215acf5bfeac3d5e7f97b59254",
    "recipe",
    "",
    r#"
[[library]]
name = "sqlite3"
kind = "static"
sources = ["sqlite3.c"]
defines = { SQLITE_OMIT_LOAD_EXTENSION = "1" }
[[install]]
from = "sqlite3.h"
to = "include/sqlite3.h"
"#,
    &[]
);
consumer!(
    sqlite,
    SQLITE,
    "C",
    r#"
archive(sqlite sqlite3)
find_package(Threads REQUIRED)
target_link_libraries(consumer PRIVATE ${sqlite} Threads::Threads)
"#,
    r#"
#include <sqlite3.h>
int main(void) {
    sqlite3 *db = 0;
    sqlite3_stmt *stmt = 0;
    if (sqlite3_open(":memory:", &db) != SQLITE_OK) return 1;
    if (sqlite3_prepare_v2(db, "select 6 * 7", -1, &stmt, 0) != SQLITE_OK) return 2;
    int ok = sqlite3_step(stmt) == SQLITE_ROW && sqlite3_column_int(stmt, 0) == 42;
    sqlite3_finalize(stmt);
    return !ok || sqlite3_close(db) != SQLITE_OK;
}
"#
);

#[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
package!(
    LUA,
    "lua/lua",
    "5.4.8",
    "https://www.lua.org/ftp/lua-5.4.8.tar.gz",
    "4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae",
    "recipe",
    "",
    if cfg!(windows) {
        r#"
[[library]]
name = "lua"
kind = "static"
sources = [
    "src/lapi.c", "src/lcode.c", "src/lctype.c", "src/ldebug.c", "src/ldo.c",
    "src/ldump.c", "src/lfunc.c", "src/lgc.c", "src/llex.c", "src/lmem.c",
    "src/lobject.c", "src/lopcodes.c", "src/lparser.c", "src/lstate.c",
    "src/lstring.c", "src/ltable.c", "src/ltm.c", "src/lundump.c", "src/lvm.c",
    "src/lzio.c", "src/lauxlib.c", "src/lbaselib.c", "src/lcorolib.c",
    "src/ldblib.c", "src/liolib.c", "src/lmathlib.c", "src/loadlib.c", "src/loslib.c",
    "src/lstrlib.c", "src/ltablib.c", "src/lutf8lib.c", "src/linit.c",
]
[[install]]
from = "src/lua.h"
to = "include/lua.h"
[[install]]
from = "src/luaconf.h"
to = "include/luaconf.h"
[[install]]
from = "src/lauxlib.h"
to = "include/lauxlib.h"
[[install]]
from = "src/lualib.h"
to = "include/lualib.h"
"#
    } else {
        r#"
[[step]]
program = "sh"
args = ["-ec", '''
cp -R src doc Makefile "$DORN_BUILD_DIR"
cd "$DORN_BUILD_DIR"
make -j2 posix CC="${CC:-cc}"
make install INSTALL_TOP="$DORN_INSTALL_DIR"
''']
"#
    },
    &[]
);
consumer!(
    #[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
    lua,
    LUA,
    "C",
    r#"
archive(lua lua)
target_link_libraries(consumer PRIVATE ${lua})
if(UNIX)
  target_link_libraries(consumer PRIVATE m ${CMAKE_DL_LIBS})
endif()
"#,
    r#"
#include <lauxlib.h>
int main(void) {
    lua_State *lua = luaL_newstate();
    if (!lua) return 1;
    int ok = luaL_dostring(lua, "return 6 * 7") == 0 && lua_tointeger(lua, -1) == 42;
    lua_close(lua);
    return !ok;
}
"#
);

package!(
    PCRE2,
    "pcre2/pcre2",
    "10.45.0",
    "https://codeload.github.com/PCRE2Project/pcre2/tar.gz/refs/tags/pcre2-10.45",
    "35ce7d21f511c4a81d7079164077d25fbc41af00f19e1b547801df905c5f0fab",
    "cmake",
    r#""cmake.PCRE2_BUILD_TESTS" = "OFF", "cmake.PCRE2_BUILD_PCRE2GREP" = "OFF""#,
    "",
    &[]
);
consumer!(
    pcre2,
    PCRE2,
    "C",
    r#"
archive(pcre2 pcre2-8-static pcre2-8)
target_link_libraries(consumer PRIVATE ${pcre2})
"#,
    r#"
#define PCRE2_STATIC
#define PCRE2_CODE_UNIT_WIDTH 8
#include <pcre2.h>
int main(void) {
    int error;
    PCRE2_SIZE offset;
    pcre2_code *re = pcre2_compile((PCRE2_SPTR)"^[a-z]+[0-9]+$", PCRE2_ZERO_TERMINATED, 0, &error, &offset, 0);
    if (!re) return 1;
    pcre2_match_data *data = pcre2_match_data_create_from_pattern(re, 0);
    int result = pcre2_match(re, (PCRE2_SPTR)"test42", 6, 0, 0, data, 0);
    pcre2_match_data_free(data);
    pcre2_code_free(re);
    return result != 1;
}
"#
);

package!(
    LIBUV,
    "libuv/libuv",
    "1.51.0",
    "https://codeload.github.com/libuv/libuv/tar.gz/refs/tags/v1.51.0",
    "27e55cf7083913bfb6826ca78cde9de7647cded648d35f24163f2d31bb9f51cd",
    "cmake",
    r#""cmake.LIBUV_BUILD_SHARED" = "OFF", "cmake.LIBUV_BUILD_TESTS" = "OFF""#,
    "",
    &[]
);
consumer!(
    libuv,
    LIBUV,
    "C",
    r#"
find_package(libuv CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE libuv::uv_a)
"#,
    r#"
#include <uv.h>
int main(void) {
    uv_loop_t loop;
    return uv_loop_init(&loop) != 0 || uv_loop_close(&loop) != 0;
}
"#
);

package!(
    YAML_CPP,
    "jbeder/yaml-cpp",
    "0.8.0",
    "https://codeload.github.com/jbeder/yaml-cpp/tar.gz/refs/tags/0.8.0",
    "fbe74bbdcee21d656715688706da3c8becfd946d92cd44705cc6098bb23b3a16",
    "cmake",
    // CMake 4 rejects this release's 3.4 policy minimum.
    r#""cmake.YAML_CPP_BUILD_TESTS" = "OFF", "cmake.YAML_CPP_BUILD_TOOLS" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5""#,
    "",
    &[]
);
consumer!(
    yaml_cpp,
    YAML_CPP,
    "CXX",
    r#"
find_package(yaml-cpp CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE yaml-cpp::yaml-cpp)
"#,
    r#"
#include <yaml-cpp/yaml.h>
int main() { return YAML::Load("answer: 42")["answer"].as<int>() != 42; }
"#
);

package!(
    INIH,
    "benhoyt/inih",
    "58.0.0",
    "https://codeload.github.com/benhoyt/inih/tar.gz/refs/tags/r58",
    "e79216260d5dffe809bda840be48ab0eec7737b2bb9f02d2275c1b46344ea7b7",
    "meson",
    r#""meson.with_INIReader" = "false""#,
    "",
    &[]
);
consumer!(
    inih,
    INIH,
    "C",
    r#"
if(MSVC)
  # Meson names this static archive libinih.a even when it builds with MSVC.
  set(CMAKE_STATIC_LIBRARY_SUFFIX ".a")
endif()
archive(inih inih libinih)
target_link_libraries(consumer PRIVATE ${inih})
"#,
    r#"
#include <ini.h>
#include <string.h>
static int handle(void *out, const char *section, const char *name, const char *value) {
    *(int *)out = !strcmp(section, "test") && !strcmp(name, "answer") && !strcmp(value, "42");
    return 1;
}
int main(void) {
    int ok = 0;
    return ini_parse_string("[test]\nanswer=42\n", handle, &ok) || !ok;
}
"#
);

#[cfg(any(unix, all(windows, target_env = "msvc")))]
package!(
    LIBOGG,
    "xiph/ogg",
    "1.3.5",
    "https://downloads.xiph.org/releases/ogg/libogg-1.3.5.tar.gz",
    "0eb4b4b9420a0f51db142ba3f9c64b333f826532dc0f48c6410ae51f4799b664",
    if cfg!(windows) { "recipe" } else { "autotools" },
    "",
    if cfg!(windows) {
        r#"
[[library]]
name = "ogg"
kind = "static"
sources = ["src/bitwise.c", "src/framing.c"]
include-dirs = ["include"]
[[install]]
from = "include/ogg/ogg.h"
to = "include/ogg/ogg.h"
[[install]]
from = "include/ogg/os_types.h"
to = "include/ogg/os_types.h"
"#
    } else {
        ""
    },
    &[]
);
consumer!(
    #[cfg(any(unix, all(windows, target_env = "msvc")))]
    libogg,
    LIBOGG,
    "C",
    r#"
archive(ogg ogg)
target_link_libraries(consumer PRIVATE ${ogg})
"#,
    r#"
#include <ogg/ogg.h>
int main(void) {
    ogg_stream_state state;
    return ogg_stream_init(&state, 42) != 0 || ogg_stream_clear(&state) != 0;
}
"#
);

package!(
    ZSTD,
    "facebook/zstd",
    "1.5.7",
    "https://codeload.github.com/facebook/zstd/tar.gz/refs/tags/v1.5.7",
    "37d7284556b20954e56e1ca85b80226768902e2edabd3b649e9e72c0c9012ee3",
    "cmake",
    r#""cmake.ZSTD_BUILD_SHARED" = "OFF", "cmake.ZSTD_BUILD_PROGRAMS" = "OFF", "cmake.ZSTD_BUILD_TESTS" = "OFF""#,
    "",
    &[]
);
consumer!(
    zstd,
    ZSTD,
    "C",
    r#"
find_package(zstd CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE zstd::libzstd_static)
"#,
    r#"
#include <string.h>
#include <zstd.h>
int main(void) {
    char encoded[128], decoded[4];
    size_t size = ZSTD_compress(encoded, sizeof encoded, "dorn", 4, 1);
    if (ZSTD_isError(size)) return 1;
    return ZSTD_decompress(decoded, sizeof decoded, encoded, size) != 4
        || memcmp(decoded, "dorn", 4) != 0;
}
"#
);

package!(
    LIBARCHIVE,
    "libarchive/libarchive",
    "3.8.1",
    "https://codeload.github.com/libarchive/libarchive/tar.gz/refs/tags/v3.8.1",
    "ad5dfe0d9a5999494c445b9bc3271d84160950bb1790cf892fb132f563d036b6",
    "cmake",
    r#""cmake.CMAKE_INSTALL_LIBDIR" = "lib", "cmake.ENABLE_TEST" = "OFF", "cmake.ENABLE_CPIO" = "OFF", "cmake.ENABLE_CAT" = "OFF", "cmake.ENABLE_UNZIP" = "OFF", "cmake.ENABLE_OPENSSL" = "OFF", "cmake.ENABLE_LIBB2" = "OFF", "cmake.ENABLE_LZ4" = "OFF", "cmake.ENABLE_LZMA" = "OFF", "cmake.ENABLE_BZip2" = "OFF", "cmake.ENABLE_LIBXML2" = "OFF", "cmake.ENABLE_EXPAT" = "OFF", "cmake.ENABLE_PCREPOSIX" = "OFF", "cmake.ENABLE_PCRE2POSIX" = "OFF", "cmake.ENABLE_ACL" = "OFF", "cmake.ENABLE_ICONV" = "OFF", "cmake.ZLIB_USE_STATIC_LIBS" = "ON""#,
    "",
    &[&ZLIB, &ZSTD]
);

#[test]
#[ignore = "downloads pinned upstream sources and needs a native toolchain"]
fn bsdtar() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    install(root, &LIBARCHIVE);
    let executable = root
        .join("prefix/bin")
        .join(format!("bsdtar{}", std::env::consts::EXE_SUFFIX));
    let tar = || {
        let mut command = Command::new(&executable);
        command.current_dir(root);
        command
    };
    let version = success(tar().arg("--version"));
    let version = String::from_utf8(version.stdout).unwrap();
    for (library, release) in [("zlib", &ZLIB), ("libzstd", &ZSTD)] {
        let expected = format!("{library}/{}", release.version);
        assert!(
            version.split_whitespace().any(|part| part == expected),
            "{version}"
        );
    }
    let payload = b"archived by Dorn-built bsdtar\n";
    write(&root.join("input.txt"), payload);
    for (flag, magic) in [
        ("--gzip", &[0x1f, 0x8b][..]),
        ("--zstd", &[0x28, 0xb5, 0x2f, 0xfd][..]),
    ] {
        success(tar().args([flag, "-cf", "output.tar", "input.txt"]));
        assert!(
            fs::read(root.join("output.tar"))
                .unwrap()
                .starts_with(magic)
        );
        let extracted = success(tar().args(["-xOf", "output.tar"]));
        assert_eq!(extracted.stdout, payload);
    }
}

#[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
package!(
    OPENSSL,
    "openssl/openssl",
    "3.5.1",
    "https://codeload.github.com/openssl/openssl/tar.gz/refs/tags/openssl-3.5.1",
    "24e3a8a1e832e29255b55d06fcc473b9f56e60555b504bf4422ca64a0d0c1426",
    "recipe",
    "",
    if cfg!(windows) {
        r#"
[[step]]
program = "perl.exe"
# The Windows Configure target looks for the winstore source relative to the working directory.
args = ["-e", '''
system($^X, 'Configure', 'VC-WIN64A', '--prefix=' . $ENV{DORN_INSTALL_DIR},
    '--libdir=lib', qw(no-shared no-module no-apps no-tests no-docs no-makedepend)) == 0
    or die 'OpenSSL Configure failed';
system('nmake.exe', '/NOLOGO', 'install_sw') == 0 or die 'OpenSSL nmake failed';
''']
"#
    } else {
        r#"
[[step]]
program = "sh"
args = ["-ec", '''
cp -R . "$DORN_BUILD_DIR"
cd "$DORN_BUILD_DIR"
perl Configure --prefix="$DORN_INSTALL_DIR" --libdir=lib no-shared no-module no-apps no-tests no-docs
make -j4
make install_sw
''']
"#
    },
    &[]
);
consumer!(
    #[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
    openssl,
    OPENSSL,
    "C",
    r#"
set(OPENSSL_ROOT_DIR "${CMAKE_PREFIX_PATH}")
set(OPENSSL_USE_STATIC_LIBS TRUE)
find_package(OpenSSL 3.5.1 EXACT REQUIRED)
target_link_libraries(consumer PRIVATE OpenSSL::SSL)
"#,
    r#"
#include <openssl/ssl.h>
int main(void) {
    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    if (!ctx) return 1;
    SSL_CTX_free(ctx);
    return 0;
}
"#
);

package!(
    LIBJPEG_TURBO,
    "libjpeg-turbo/libjpeg-turbo",
    "3.1.1",
    "https://codeload.github.com/libjpeg-turbo/libjpeg-turbo/tar.gz/refs/tags/3.1.1",
    "304165ae11e64ab752e9cfc07c37bfdc87abd0bfe4bc699e59f34036d9c84f72",
    "cmake",
    r#""cmake.ENABLE_SHARED" = "OFF", "cmake.WITH_SIMD" = "OFF""#,
    "",
    &[]
);
consumer!(
    libjpeg_turbo,
    LIBJPEG_TURBO,
    "C",
    r#"
archive(jpeg turbojpeg-static turbojpeg)
target_link_libraries(consumer PRIVATE ${jpeg})
"#,
    r#"
#include <turbojpeg.h>
int main(void) {
    tjhandle compressor = tj3Init(TJINIT_COMPRESS);
    if (!compressor) return 1;
    tj3Destroy(compressor);
    return 0;
}
"#
);

package!(
    BOOST,
    "boostorg/boost",
    "1.88.0",
    "https://github.com/boostorg/boost/releases/download/boost-1.88.0/boost-1.88.0-cmake.tar.gz",
    "dcea50f40ba1ecfc448fdf886c0165cf3e525fef2c9e3e080b9804e8117b9694",
    "cmake",
    r#""cmake.BOOST_INCLUDE_LIBRARIES" = "program_options;optional", "cmake.BUILD_TESTING" = "OFF""#,
    "",
    &[]
);
consumer!(
    boost,
    BOOST,
    "CXX",
    r#"
find_package(Boost CONFIG REQUIRED COMPONENTS program_options optional PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE Boost::program_options Boost::optional)
"#,
    r#"
#include <boost/optional.hpp>
#include <boost/program_options.hpp>
int main() {
    namespace po = boost::program_options;
    po::options_description opts;
    opts.add_options()("value", po::value<int>(), "input value");
    const char *argv[] = {"consumer", "--value", "42"};
    po::variables_map values;
    po::store(po::parse_command_line(3, argv, opts), values);
    boost::optional<int> value = values["value"].as<int>();
    return value != 42;
}
"#
);

package!(
    ABSEIL,
    "abseil/abseil-cpp",
    "20240722.0.0",
    "https://codeload.github.com/abseil/abseil-cpp/tar.gz/refs/tags/20240722.0",
    "f50e5ac311a81382da7fa75b97310e4b9006474f9560ac46f54a9967f07d4ae3",
    "cmake",
    r#""cmake.ABSL_PROPAGATE_CXX_STD" = "ON", "cmake.CMAKE_CXX_STANDARD" = "17""#,
    "",
    &[]
);
consumer!(
    abseil,
    ABSEIL,
    "CXX",
    r#"
find_package(absl CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE absl::strings)
"#,
    r#"
#include <absl/strings/str_cat.h>
int main() { return absl::StrCat("answer=", 42) != "answer=42"; }
"#
);

package!(
    PROTOBUF,
    "protocolbuffers/protobuf",
    "28.3.0",
    "https://github.com/protocolbuffers/protobuf/releases/download/v28.3/protobuf-28.3.tar.gz",
    "7c3ebd7aaedd86fa5dc479a0fda803f602caaf78d8aff7ce83b89e1b8ae7442a",
    "cmake",
    // Protobuf defaults to /MT, but the external Abseil and consumer use /MD.
    if cfg!(windows) {
        r#""cmake.protobuf_BUILD_TESTS" = "OFF", "cmake.protobuf_BUILD_PROTOC_BINARIES" = "OFF", "cmake.protobuf_BUILD_LIBPROTOC" = "OFF", "cmake.protobuf_ABSL_PROVIDER" = "package", "cmake.protobuf_WITH_ZLIB" = "OFF", "cmake.CMAKE_CXX_STANDARD" = "17", "cmake.protobuf_MSVC_STATIC_RUNTIME" = "OFF""#
    } else {
        r#""cmake.protobuf_BUILD_TESTS" = "OFF", "cmake.protobuf_BUILD_PROTOC_BINARIES" = "OFF", "cmake.protobuf_BUILD_LIBPROTOC" = "OFF", "cmake.protobuf_ABSL_PROVIDER" = "package", "cmake.protobuf_WITH_ZLIB" = "OFF", "cmake.CMAKE_CXX_STANDARD" = "17""#
    },
    "",
    &[&ABSEIL]
);
consumer!(
    protobuf,
    PROTOBUF,
    "CXX",
    r#"
find_package(absl CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
find_package(Protobuf CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE protobuf::libprotobuf)
"#,
    r#"
#include <google/protobuf/wrappers.pb.h>
int main() {
    google::protobuf::Int32Value orig, decoded;
    orig.set_value(42);
    return !decoded.ParseFromString(orig.SerializeAsString()) || decoded.value() != 42;
}
"#
);

#[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
package!(
    CURL,
    "curl/curl",
    "8.14.1",
    "https://curl.se/download/curl-8.14.1.tar.gz",
    "6766ada7101d292b42b8b15681120acd68effa4a9660935853cf6d61f0d984d4",
    "cmake",
    if cfg!(windows) {
        r#""cmake.BUILD_CURL_EXE" = "OFF", "cmake.BUILD_STATIC_LIBS" = "ON", "cmake.BUILD_TESTING" = "OFF", "cmake.BUILD_LIBCURL_DOCS" = "OFF", "cmake.BUILD_MISC_DOCS" = "OFF", "cmake.HTTP_ONLY" = "ON", "cmake.CURL_USE_OPENSSL" = "OFF", "cmake.CURL_USE_SCHANNEL" = "ON", "cmake.CURL_ZLIB" = "ON", "cmake.ZLIB_USE_STATIC_LIBS" = "ON", "cmake.CURL_ZSTD" = "OFF", "cmake.CURL_BROTLI" = "OFF", "cmake.CURL_USE_LIBPSL" = "OFF", "cmake.CURL_USE_LIBSSH2" = "OFF", "cmake.USE_NGHTTP2" = "OFF", "cmake.USE_LIBIDN2" = "OFF", "cmake.CURL_USE_PKGCONFIG" = "OFF""#
    } else {
        r#""cmake.BUILD_CURL_EXE" = "OFF", "cmake.BUILD_STATIC_LIBS" = "ON", "cmake.BUILD_TESTING" = "OFF", "cmake.BUILD_LIBCURL_DOCS" = "OFF", "cmake.BUILD_MISC_DOCS" = "OFF", "cmake.HTTP_ONLY" = "ON", "cmake.CURL_USE_OPENSSL" = "ON", "cmake.OPENSSL_USE_STATIC_LIBS" = "ON", "cmake.CURL_ZLIB" = "ON", "cmake.ZLIB_USE_STATIC_LIBS" = "ON", "cmake.CURL_ZSTD" = "OFF", "cmake.CURL_BROTLI" = "OFF", "cmake.CURL_USE_LIBPSL" = "OFF", "cmake.CURL_USE_LIBSSH2" = "OFF", "cmake.USE_NGHTTP2" = "OFF", "cmake.USE_LIBIDN2" = "OFF", "cmake.CURL_USE_PKGCONFIG" = "OFF""#
    },
    "",
    if cfg!(windows) {
        &[&ZLIB]
    } else {
        &[&OPENSSL, &ZLIB]
    }
);
consumer!(
    #[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
    curl,
    CURL,
    "C",
    r#"
if(WIN32)
  set(ZLIB_USE_STATIC_LIBS TRUE)
  find_package(CURL CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
  target_link_libraries(consumer PRIVATE CURL::libcurl)
else()
  set(OPENSSL_ROOT_DIR "${CMAKE_PREFIX_PATH}")
  set(OPENSSL_USE_STATIC_LIBS TRUE)
  find_package(OpenSSL 3.5.1 EXACT REQUIRED)
  archive(zlib zlibstatic z)
  find_package(CURL CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
  target_link_libraries(consumer PRIVATE CURL::libcurl OpenSSL::SSL ${zlib})
endif()
"#,
    r#"
#include <curl/curl.h>
#include <string.h>
int main(void) {
    const curl_version_info_data *info = curl_version_info(CURLVERSION_NOW);
    CURL *curl = curl_easy_init();
    if (!curl) return 1;
    curl_easy_cleanup(curl);
#ifdef _WIN32
    const char *ssl = "Schannel";
#else
    const char *ssl = "OpenSSL/3.5.1";
#endif
    return !info->ssl_version || strstr(info->ssl_version, ssl) == 0
        || !info->libz_version || strcmp(info->libz_version, "1.3.1") != 0;
}
"#
);

package!(
    LIBXML2,
    "gnome/libxml2",
    "2.14.4",
    "https://codeload.github.com/GNOME/libxml2/tar.gz/refs/tags/v2.14.4",
    "fe59cb94cf6f2ca18d57f3a99e9509d2dd555bbd930e00f637eb3b8ba886c468",
    "cmake",
    r#""cmake.LIBXML2_WITH_ICONV" = "OFF", "cmake.LIBXML2_WITH_PYTHON" = "OFF", "cmake.LIBXML2_WITH_TESTS" = "OFF", "cmake.LIBXML2_WITH_PROGRAMS" = "OFF", "cmake.LIBXML2_WITH_MODULES" = "OFF""#,
    "",
    &[]
);
consumer!(
    libxml2,
    LIBXML2,
    "C",
    r#"
find_package(LibXml2 CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE LibXml2::LibXml2)
"#,
    r#"
#include <libxml/parser.h>
int main(void) {
    xmlDocPtr doc = xmlReadMemory("<answer/>", 9, "input.xml", 0, XML_PARSE_NONET);
    if (!doc) return 1;
    int ok = xmlStrEqual(xmlDocGetRootElement(doc)->name, BAD_CAST "answer");
    xmlFreeDoc(doc);
    return !ok;
}
"#
);

package!(
    FREETYPE,
    "freetype/freetype",
    "2.13.3",
    "https://codeload.github.com/freetype/freetype/tar.gz/refs/tags/VER-2-13-3",
    "bc5c898e4756d373e0d991bab053036c5eb2aa7c0d5c67e8662ddc6da40c4103",
    "cmake",
    r#""cmake.FT_REQUIRE_PNG" = "ON", "cmake.FT_REQUIRE_ZLIB" = "ON", "cmake.ZLIB_USE_STATIC_LIBS" = "ON", "cmake.FT_DISABLE_HARFBUZZ" = "ON", "cmake.FT_DISABLE_BROTLI" = "ON", "cmake.FT_DISABLE_BZIP2" = "ON""#,
    "",
    &[&LIBPNG]
);
consumer!(
    freetype,
    FREETYPE,
    "C",
    r#"
archive(ft freetype)
archive(png png16_static libpng16_static png16)
archive(zlib zlibstatic z)
target_include_directories(consumer PRIVATE "${CMAKE_PREFIX_PATH}/include/freetype2")
target_link_libraries(consumer PRIVATE ${ft} ${png} ${zlib})
if(UNIX)
  target_link_libraries(consumer PRIVATE m)
endif()
"#,
    r#"
#include <ft2build.h>
#include FT_FREETYPE_H
int main(void) {
    FT_Library ft;
    if (FT_Init_FreeType(&ft)) return 1;
    return FT_Done_FreeType(ft);
}
"#
);

package!(
    HARFBUZZ,
    "harfbuzz/harfbuzz",
    "11.2.1",
    "https://codeload.github.com/harfbuzz/harfbuzz/tar.gz/refs/tags/11.2.1",
    "057d5754c3ac0c499bbf4d729d52acf134c7bb4ba8868ba22e84ae96bc272816",
    "cmake",
    r#""cmake.HB_HAVE_FREETYPE" = "ON", "cmake.HB_BUILD_SUBSET" = "OFF", "cmake.HB_BUILD_UTILS" = "OFF""#,
    "",
    &[&FREETYPE]
);
consumer!(
    harfbuzz,
    HARFBUZZ,
    "CXX",
    r#"
archive(hb harfbuzz)
archive(ft freetype)
archive(png png16_static libpng16_static png16)
archive(zlib zlibstatic z)
target_include_directories(consumer PRIVATE "${CMAKE_PREFIX_PATH}/include/freetype2")
target_link_libraries(consumer PRIVATE ${hb} ${ft} ${png} ${zlib})
if(CMAKE_SYSTEM_NAME STREQUAL "Darwin")
  find_library(core_foundation CoreFoundation REQUIRED)
  find_library(core_graphics CoreGraphics REQUIRED)
  find_library(core_text CoreText REQUIRED)
  target_link_libraries(consumer PRIVATE ${core_foundation} ${core_graphics} ${core_text})
endif()
if(UNIX)
  target_link_libraries(consumer PRIVATE m)
endif()
"#,
    r#"
#include <harfbuzz/hb-ft.h>
int main() {
    auto *buffer = hb_buffer_create();
    hb_buffer_add_utf8(buffer, "dorn", -1, 0, -1);
    auto *font = hb_font_create(hb_face_get_empty());
    hb_ft_font_set_funcs(font);
    hb_buffer_guess_segment_properties(buffer);
    hb_shape(font, buffer, nullptr, 0);
    const auto length = hb_buffer_get_length(buffer);
    hb_font_destroy(font);
    hb_buffer_destroy(buffer);
    return length != 4;
}
"#
);

package!(
    GLFW,
    "glfw/glfw",
    "3.4.0",
    "https://codeload.github.com/glfw/glfw/tar.gz/refs/tags/3.4",
    "c038d34200234d071fae9345bc455e4a8f2f544ab60150765d7704e08f3dac01",
    "cmake",
    // The Win32 backend avoids a zero-length platform table in MSVC; the consumer still selects Null.
    r#""cmake.GLFW_BUILD_COCOA" = "OFF", "cmake.GLFW_BUILD_X11" = "OFF", "cmake.GLFW_BUILD_WAYLAND" = "OFF", "cmake.GLFW_BUILD_DOCS" = "OFF", "cmake.GLFW_BUILD_EXAMPLES" = "OFF", "cmake.GLFW_BUILD_TESTS" = "OFF""#,
    "",
    &[]
);
consumer!(
    glfw,
    GLFW,
    "C",
    r#"
find_package(glfw3 CONFIG REQUIRED PATHS "${CMAKE_PREFIX_PATH}" NO_DEFAULT_PATH)
target_link_libraries(consumer PRIVATE glfw)
"#,
    r#"
#define GLFW_INCLUDE_NONE
#include <GLFW/glfw3.h>
int main(void) {
    glfwInitHint(GLFW_PLATFORM, GLFW_PLATFORM_NULL);
    if (!glfwInit()) return 1;
    glfwWindowHint(GLFW_CLIENT_API, GLFW_NO_API);
    GLFWwindow *window = glfwCreateWindow(64, 64, "headless", 0, 0);
    if (!window) return 2;
    glfwDestroyWindow(window);
    glfwTerminate();
    return 0;
}
"#
);

#[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
package!(
    ICU,
    "unicode-org/icu",
    "77.1.0",
    "https://github.com/unicode-org/icu/releases/download/release-77-1/icu4c-77_1-src.tgz",
    "588e431f77327c39031ffbb8843c0e3bc122c211374485fa87dc5f3faff24061",
    "recipe",
    "",
    if cfg!(windows) {
        r#"
[[step]]
program = "perl.exe"
# The isolated recipe environment does not provide FileTracker's application-data paths.
args = ["-MFile::Copy=copy", "-MFile::Path=make_path", "-e", '''
system('MSBuild.exe', 'source/allinone/allinone.sln',
    qw(/t:makedata /p:Configuration=Release /p:Platform=x64 /p:TrackFileAccess=false
       /m:2 /nologo /noAutoResponse /nr:false)) == 0
    or die 'ICU MSBuild failed';
my $prefix = $ENV{DORN_INSTALL_DIR};
make_path("$prefix/bin", "$prefix/lib", "$prefix/include/unicode");
copy($_, "$prefix/bin") or die "copy $_: $!" for qw(bin64/icuuc77.dll bin64/icudt77.dll);
copy('lib64/icuuc.lib', "$prefix/lib") or die "copy icuuc.lib: $!";
copy($_, "$prefix/include/unicode") or die "copy $_: $!" for glob('source/common/unicode/*.h');
''']
"#
    } else {
        r#"
[[step]]
program = "sh"
args = ["-ec", '''
src="$PWD"
cd "$DORN_BUILD_DIR"
# This release ships data/in; don't run a sandbox-incompatible Python to regenerate test rules.
if [ "$(uname -s)" = Darwin ]; then
    export ac_cv_prog_PYTHON=
fi
"$src/source/configure" --prefix="$DORN_INSTALL_DIR" --enable-static --disable-shared --disable-tests --disable-samples --disable-extras --disable-icuio --with-data-packaging=static
make -j4
make install
''']
"#
    },
    &[]
);
consumer!(
    #[cfg(any(unix, all(windows, target_arch = "x86_64", target_env = "msvc")))]
    icu,
    ICU,
    "CXX",
    r#"
archive(uc icuuc)
if(UNIX AND NOT IS_SYMLINK "${CMAKE_PREFIX_PATH}/lib/icu/current")
  message(FATAL_ERROR "The upstream ICU directory symlink was not preserved")
endif()
if(WIN32)
  target_link_libraries(consumer PRIVATE ${uc})
  foreach(dll icuuc77.dll icudt77.dll)
    configure_file("${CMAKE_PREFIX_PATH}/bin/${dll}" "${CMAKE_CURRENT_BINARY_DIR}/${dll}" COPYONLY)
  endforeach()
else()
  archive(data icudata)
  find_package(Threads REQUIRED)
  target_link_libraries(consumer PRIVATE ${uc} ${data} Threads::Threads ${CMAKE_DL_LIBS})
endif()
"#,
    r#"
#include <unicode/unorm2.h>
int main() {
    UErrorCode status = U_ZERO_ERROR;
    const UChar decomposed[] = {0x0065, 0x0301};
    UChar output[8];
    const auto* nfc = unorm2_getNFCInstance(&status);
    if (U_FAILURE(status)) return 1;
    auto length = unorm2_normalize(nfc, decomposed, 2, output, 8, &status);
    return U_FAILURE(status) || length != 1 || output[0] != 0x00e9;
}
"#
);
