use std::{fs, path::Path, process::Command};

use boba_core::Digest;
use sha2::{Digest as _, Sha256};

const ARCHIVE: &str = "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz";
// Nixpkgs 24.11 publishes this SHA-256 for the upstream release asset and zlib.net mirror.
const SHA256: &str = "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23";

fn fixture(root: &Path) -> Digest {
    let registry = root.join("registry");
    fs::create_dir_all(registry.join("index/madler")).unwrap();
    let output = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            "120",
            ARCHIVE,
        ])
        .output()
        .expect("curl required for the zlib fixture");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(format!("{:x}", Sha256::digest(&output.stdout)), SHA256);
    let digest = Digest::of(&output.stdout);
    fs::write(registry.join("zlib-1.3.1.tar.gz"), output.stdout).unwrap();
    let url = "https://zlib.fixture.invalid/";
    fs::write(
        registry.join("config.toml"),
        format!("index = 1\nprotocol = 'boba'\nurl = '{url}'\n"),
    )
    .unwrap();
    fs::write(registry.join("index/madler/zlib.toml"), format!(r#"
[[version]]
version = "1.3.1"
checksum = "{digest}"
archive = "zlib-1.3.1.tar.gz"
build = {{ backend = "cmake", options = {{ "cmake.ZLIB_BUILD_EXAMPLES" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5", "cmake.CMAKE_PLATFORM_NO_VERSIONED_SONAME" = "ON" }} }}
"#)).unwrap();
    fs::write(
        root.join("boba.toml"),
        format!(
            r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = {{ protocol = "boba", url = "{url}", index = "registry" }}
[dependencies]
"madler/zlib" = {{ registry = "fixture", version = "1.3" }}
"#
        ),
    )
    .unwrap();
    digest
}

fn cas_objects(cas: &boba_cas::LocalCas) -> Vec<Digest> {
    let mut digests = Vec::new();
    for shard in fs::read_dir(cas.root().join("objects")).unwrap() {
        let shard = shard.unwrap();
        let prefix = shard.file_name().into_string().unwrap();
        for object in fs::read_dir(shard.path()).unwrap() {
            let name = object.unwrap().file_name().into_string().unwrap();
            digests.push(format!("blake3:{prefix}{name}").parse().unwrap());
        }
    }
    digests.sort_unstable();
    digests
}

fn command_output(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn compile_consumer(root: &Path, prefix: &Path) {
    fs::write(root.join("CMakeLists.txt"), r#"
cmake_minimum_required(VERSION 3.24)
project(zlib_consumer C)
set(ZLIB_USE_STATIC_LIBS ON)
find_package(ZLIB REQUIRED)
cmake_path(IS_PREFIX CMAKE_PREFIX_PATH "${ZLIB_LIBRARY_RELEASE}" NORMALIZE installed_zlib)
if(NOT installed_zlib)
  message(FATAL_ERROR "ZLIB must be linked from the Boba prefix: ${ZLIB_LIBRARY_RELEASE}")
endif()
add_executable(consumer main.c)
target_link_libraries(consumer PRIVATE ZLIB::ZLIB)
set_target_properties(consumer PROPERTIES RUNTIME_OUTPUT_DIRECTORY_RELEASE "${CMAKE_BINARY_DIR}/bin")
"#).unwrap();
    fs::write(
        root.join("main.c"),
        r#"
#include <stdio.h>
#include <string.h>
#include <zlib.h>

int main(void) {
    const unsigned char input[] = "boba zlib round trip";
    unsigned char compressed[128], restored[sizeof input];
    uLongf compressed_size = sizeof compressed, restored_size = sizeof restored;
    if (compress(compressed, &compressed_size, input, sizeof input) != Z_OK ||
        uncompress(restored, &restored_size, compressed, compressed_size) != Z_OK ||
        restored_size != sizeof input || memcmp(input, restored, sizeof input) != 0)
        return 1;
    puts(zlibVersion());
    return 0;
}
"#,
    )
    .unwrap();
    let mut prefix_arg = std::ffi::OsString::from("-DCMAKE_PREFIX_PATH=");
    prefix_arg.push(prefix);
    command_output(
        Command::new("cmake")
            .current_dir(root)
            .args([
                "-S",
                ".",
                "-B",
                "consumer-build",
                "-DCMAKE_BUILD_TYPE=Release",
            ])
            .arg(prefix_arg),
    );
    command_output(Command::new("cmake").current_dir(root).args([
        "--build",
        "consumer-build",
        "--config",
        "Release",
    ]));
    let program = format!(
        "consumer-build/bin/consumer{}",
        std::env::consts::EXE_SUFFIX
    );
    let version = command_output(&mut Command::new(root.join(program)));
    assert!(
        version.contains("1.3.1"),
        "unexpected zlib version: {version}"
    );
    print!("consumer zlibVersion(): {version}");
}

#[test]
#[ignore = "requires network access, curl, CMake, and a native C compiler"]
fn zlib_build_reuses_the_binary_cache() {
    let temp = tempfile::tempdir().unwrap();
    let digest = fixture(temp.path());
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_boba"));
        if cfg!(target_os = "macos") && std::env::var_os("CC").is_none() {
            command.env("CC", "/usr/bin/clang");
        }
        let output = command
            .current_dir(temp.path())
            .args(["--cache-dir", "cache"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "boba {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        print!("{stdout}");
        stdout
    };
    run(&["lock"]);
    run(&["fetch"]);
    let cas = boba_cas::LocalCas::open(temp.path().join("cache/cas")).unwrap();
    cas.verify(&digest).unwrap();
    let first = run(&["build"]);
    let key = first
        .strip_prefix("built madler/zlib 1.3.1 ")
        .unwrap()
        .trim();
    assert!(key.len() == 12 && key.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(run(&["build"]), format!("cached madler/zlib 1.3.1 {key}\n"));

    let before = cas_objects(&cas);
    assert!(run(&["install"]).starts_with("installed madler/zlib 1.3.1 -> "));
    let prefix = temp.path().join(".boba/prefix");
    assert!(
        prefix
            .join(".boba/receipts/madler__zlib-1.3.1.toml")
            .is_file()
    );
    compile_consumer(temp.path(), &prefix);
    run(&["install", "--verify"]);
    assert_eq!(cas_objects(&cas), before);
    for digest in before {
        cas.verify(&digest).unwrap();
        assert!(
            fs::metadata(cas.path(&digest))
                .unwrap()
                .permissions()
                .readonly()
        );
    }
    println!("verified installed files and original read-only CAS objects");
}
