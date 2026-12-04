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
}
