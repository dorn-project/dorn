use std::{fs, path::Path, process::Command};

use boba_core::Digest;
use sha2::{Digest as _, Sha256};

const ARCHIVE: &str = "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz";
// Nixpkgs 24.11 publishes this SHA-256 for the upstream release asset and zlib.net mirror.
const SHA256: &str = "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23";
const LZ4_ARCHIVE: &str = "https://github.com/lz4/lz4/releases/download/v1.10.0/lz4-1.10.0.tar.gz";
const LZ4_SHA256: &str = "537512904744b35e232912055ccf8ec66d768639ff3abe5788d90d792ec5f48b";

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
sha256 = "{SHA256}"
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

fn run_consumer(command: &mut Command, prefix: &Path) -> String {
    if cfg!(windows) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        command.env(
            "PATH",
            std::env::join_paths(
                std::iter::once(prefix.join("bin")).chain(std::env::split_paths(&path)),
            )
            .unwrap(),
        );
    }
    command_output(command)
}

fn native_consumer_compiler() -> (boba_toolchain::Toolchain, boba_toolchain::ProbeEnv) {
    let mut env = boba_toolchain::ProbeEnv::from_process();
    if cfg!(target_os = "macos") && !env.vars.contains_key("CC") {
        env.vars.insert("CC".into(), "/usr/bin/clang".into());
    }
    let target = boba_core::Target::host();
    let toolchain = boba_toolchain::detect(&env)
        .0
        .into_iter()
        .filter(|tc| tc.target == target)
        .min_by_key(|tc| cfg!(windows) && tc.runtime.is_none())
        .expect("native compiler");
    let env = boba_toolchain::msvc_build_env(env, &toolchain).unwrap();
    (toolchain, env)
}

fn compile_consumer(root: &Path, prefix: &Path, shared: bool, dll_dir: Option<&Path>) {
    fs::write(root.join("CMakeLists.txt"), r#"
cmake_minimum_required(VERSION 3.24)
project(zlib_consumer C)
find_package(ZLIB REQUIRED)
cmake_path(IS_PREFIX CMAKE_PREFIX_PATH "${ZLIB_LIBRARY_RELEASE}" NORMALIZE installed_zlib)
if(NOT installed_zlib)
  message(FATAL_ERROR "ZLIB must be linked from the Boba prefix: ${ZLIB_LIBRARY_RELEASE}")
endif()
if(WIN32 AND NOT ZLIB_USE_STATIC_LIBS AND NOT ZLIB_LIBRARY_RELEASE MATCHES "/zlib[.]lib$")
  message(FATAL_ERROR "Expected the zlib import library: ${ZLIB_LIBRARY_RELEASE}")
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
            .arg(if shared {
                "-DZLIB_USE_STATIC_LIBS=OFF"
            } else {
                "-DZLIB_USE_STATIC_LIBS=ON"
            })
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
    let mut consumer = Command::new(root.join(program));
    consumer.env_remove("LD_LIBRARY_PATH");
    let version = if let Some(dir) = dll_dir {
        command_output(consumer.env("PATH", dir))
    } else {
        run_consumer(&mut consumer, prefix)
    };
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
    compile_consumer(temp.path(), &prefix, false, None);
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

#[cfg(windows)]
#[test]
#[ignore = "requires network access, curl, CMake, and a native C compiler"]
fn zlib_shared_windows_installs_and_loads_dll() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    let index = root.join("registry/index/madler/zlib.toml");
    let metadata = fs::read_to_string(&index).unwrap();
    fs::write(
        &index,
        metadata.replace("options = {", "options = { shared = \"ON\","),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let stdout = command_output(
            Command::new(env!("CARGO_BIN_EXE_boba"))
                .current_dir(root)
                .args(["--cache-dir", "cache"])
                .args(args),
        );
        print!("{stdout}");
        stdout
    };
    run(&["lock"]);
    let first = run(&["build"]);
    let key = first.strip_prefix("built madler/zlib 1.3.1 ").unwrap();
    assert_eq!(run(&["build"]), format!("cached madler/zlib 1.3.1 {key}"));
    let installed = run(&["install"]);
    let prefix = root.join(".boba/prefix");
    assert!(prefix.join("bin/zlib1.dll").is_file());
    assert!(prefix.join("lib/zlib.lib").is_file());
    let installed_prefix = installed
        .lines()
        .find_map(|line| line.strip_prefix("installed madler/zlib 1.3.1 -> "))
        .unwrap();
    let dll_dir = installed
        .lines()
        .find_map(|line| line.strip_prefix("Add to PATH to run programs using these DLLs: "))
        .unwrap();
    assert!(!installed_prefix.starts_with(r"\\?\"));
    assert!(!dll_dir.starts_with(r"\\?\"));
    assert_eq!(
        Path::new(installed_prefix).canonicalize().unwrap(),
        prefix.canonicalize().unwrap()
    );
    assert_eq!(
        Path::new(dll_dir).canonicalize().unwrap(),
        prefix.join("bin").canonicalize().unwrap()
    );
    compile_consumer(root, &prefix, true, Some(Path::new(dll_dir)));
    run(&["install", "--verify"]);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires network access, curl, CMake, and a native C compiler"]
fn zlib_shared_elf_has_origin_runpath() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    let index = root.join("registry/index/madler/zlib.toml");
    let metadata = fs::read_to_string(&index).unwrap();
    fs::write(
        &index,
        metadata.replace("options = {", "options = { shared = \"ON\","),
    )
    .unwrap();
    let run = |args: &[&str]| {
        print!(
            "{}",
            command_output(
                Command::new(env!("CARGO_BIN_EXE_boba"))
                    .current_dir(root)
                    .args(["--cache-dir", "cache"])
                    .args(args)
            )
        );
    };
    run(&["lock"]);
    run(&["install"]);
    let prefix = root.join(".boba/prefix");
    let library = prefix.join("lib/libz.so");
    assert!(library.is_file());
    let cas = boba_cas::LocalCas::open(root.join("cache/cas")).unwrap();
    let artifact = boba_cache::ArtifactManifest::capture(&cas, &prefix).unwrap();
    assert!(
        !artifact
            .files
            .iter()
            .find(|file| file.path == "lib/libz.so")
            .unwrap()
            .needs_relocation
    );
    println!("zlib shared library has an origin-relative RUNPATH");
    compile_consumer(root, &prefix, true, None);
    run(&["install", "--verify"]);
}

#[test]
#[ignore = "requires network access, curl, Meson, Ninja, and a native C compiler"]
fn inih_meson_installs_and_links_a_consumer() {
    #[cfg(not(windows))]
    if Command::new("meson").arg("--version").output().is_err() {
        eprintln!("skipping inih: Meson is not installed");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "https://codeload.github.com/benhoyt/inih/tar.gz/refs/tags/r58",
        ])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(&archive.stdout)),
        "e79216260d5dffe809bda840be48ab0eec7737b2bb9f02d2275c1b46344ea7b7"
    );
    let digest = Digest::of(&archive.stdout);
    fs::create_dir_all(root.join("registry/index/benhoyt")).unwrap();
    fs::write(root.join("registry/inih-r58.tar.gz"), archive.stdout).unwrap();
    fs::write(
        root.join("registry/config.toml"),
        "index = 1\nprotocol = 'boba'\nurl = 'https://inih.fixture.invalid/'\n",
    )
    .unwrap();
    fs::write(
        root.join("registry/index/benhoyt/inih.toml"),
        format!(
            r#"
[[version]]
version = "58.0.0"
checksum = "{digest}"
archive = "inih-r58.tar.gz"
build = {{ backend = "meson", options = {{ "meson.with_INIReader" = "false" }} }}
"#
        ),
    )
    .unwrap();
    fs::write(
        root.join("boba.toml"),
        r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = { url = "registry" }
[dependencies]
"benhoyt/inih" = { registry = "fixture", version = "58" }
"#,
    )
    .unwrap();
    let (toolchain, env) = native_consumer_compiler();
    let run = |args: &[&str]| {
        let output = command_output(
            Command::new(env!("CARGO_BIN_EXE_boba"))
                .current_dir(root)
                .env("CC", &toolchain.cc)
                .args(["--cache-dir", "cache"])
                .args(args),
        );
        print!("{output}");
        output
    };
    run(&["lock"]);
    assert!(run(&["build"]).starts_with("built benhoyt/inih 58.0.0 "));
    assert!(run(&["build"]).starts_with("cached benhoyt/inih 58.0.0 "));
    assert!(run(&["install"]).starts_with("installed benhoyt/inih 58.0.0 -> "));
    fs::write(
        root.join("consumer.c"),
        r#"
#include <ini.h>
#include <stdio.h>
#include <string.h>
static int handle(void *seen, const char *section, const char *name, const char *value) {
    *(int *)seen = !strcmp(section, "test") && !strcmp(name, "answer") && !strcmp(value, "42");
    return 1;
}
int main(void) {
    int seen = 0;
    if (ini_parse_string("[test]\nanswer=42\n", handle, &seen) || !seen) return 1;
    puts("inih parsed test.answer=42");
    return 0;
}
"#,
    )
    .unwrap();
    let prefix = root.join(".boba/prefix");
    let out = root.join(format!("consumer{}", std::env::consts::EXE_SUFFIX));
    let mut cc = Command::new(&toolchain.cc);
    cc.current_dir(root);
    if cfg!(windows) {
        cc.envs(&env.vars)
            .env("PATH", std::env::join_paths(&env.path_dirs).unwrap());
    }
    if toolchain.target.env == boba_core::Env::Msvc {
        cc.args(["/nologo", "/MD", "/I"])
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(format!("/Fe{}", out.display()))
            .arg("/link")
            .arg(prefix.join("lib/libinih.a"));
    } else {
        cc.arg("-I")
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(prefix.join("lib/libinih.a"))
            .arg("-o")
            .arg(&out);
    }
    command_output(&mut cc);
    let result = run_consumer(&mut Command::new(out), &prefix);
    assert_eq!(result.trim(), "inih parsed test.answer=42");
    print!("{result}");
}

#[cfg(unix)]
#[test]
#[ignore = "requires network access, curl, make, and a native C compiler"]
fn libogg_autotools_installs_and_links_from_a_signed_remote_cache() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let archive = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "https://downloads.xiph.org/releases/ogg/libogg-1.3.5.tar.gz",
        ])
        .output()
        .unwrap();
    assert!(
        archive.status.success(),
        "{}",
        String::from_utf8_lossy(&archive.stderr)
    );
    assert_eq!(
        format!("{:x}", Sha256::digest(&archive.stdout)),
        "0eb4b4b9420a0f51db142ba3f9c64b333f826532dc0f48c6410ae51f4799b664"
    );
    let digest = Digest::of(&archive.stdout);
    fs::create_dir_all(root.join("registry/index/xiph")).unwrap();
    fs::write(root.join("registry/libogg.tar.gz"), archive.stdout).unwrap();
    fs::write(
        root.join("registry/config.toml"),
        "index = 1\nprotocol = 'boba'\nurl = 'https://ogg.fixture.invalid/'\n",
    )
    .unwrap();
    fs::write(
        root.join("registry/index/xiph/ogg.toml"),
        format!(
            r#"
[[version]]
version = "1.3.5"
checksum = "{digest}"
archive = "libogg.tar.gz"
language = "c"
build = {{ backend = "autotools" }}
"#
        ),
    )
    .unwrap();
    let url = url::Url::from_directory_path(root.join("remote")).unwrap();
    fs::write(
        root.join("boba.toml"),
        format!(
            r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = {{ url = "registry" }}
[dependencies]
"xiph/ogg" = {{ registry = "fixture", version = "1.3" }}
[cache]
remote = "{url}"
trusted-keys = ["ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="]
"#
        ),
    )
    .unwrap();
    let seed = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    let seed: Vec<_> = seed
        .as_bytes()
        .chunks_exact(2)
        .map(|hex| u8::from_str_radix(std::str::from_utf8(hex).unwrap(), 16).unwrap())
        .collect();
    fs::write(root.join("test-seed"), seed).unwrap();
    let mut env = boba_toolchain::ProbeEnv::from_process();
    if cfg!(target_os = "macos") && !env.vars.contains_key("CC") {
        env.vars.insert("CC".into(), "/usr/bin/clang".into());
    }
    let toolchain = boba_toolchain::detect(&env)
        .0
        .into_iter()
        .find(|tc| tc.target == boba_core::Target::host())
        .expect("native compiler");
    let command = |cache: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_boba"));
        cmd.current_dir(root)
            .env("CC", &toolchain.cc)
            .args(["--cache-dir", cache]);
        cmd
    };
    command_output(command("cache").arg("lock"));
    let built = command_output(command("cache").arg("build"));
    assert!(built.starts_with("built xiph/ogg 1.3.5 "));
    print!("{built}");
    let shard = fs::read_dir(root.join("cache/binary-cache/index-v3"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let entry = fs::read_dir(shard.path()).unwrap().next().unwrap().unwrap();
    let key = format!(
        "{}{}",
        shard.file_name().to_str().unwrap(),
        entry.file_name().to_str().unwrap()
    );
    let denied = command("cache")
        .args(["cache", "push", &key, "--signing-key", "test-seed"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(!root.join("remote").exists());
    let pushed = command_output(command("cache").args([
        "cache",
        "push",
        &key,
        "--allow-write",
        "--signing-key",
        "test-seed",
    ]));
    assert!(pushed.starts_with("pushed "));
    println!("pushed signed libogg artifact to file cache");
    fs::remove_file(root.join("registry/libogg.tar.gz")).unwrap();
    let cached = command_output(command("fresh-cache").arg("build"));
    assert!(cached.starts_with("cached xiph/ogg 1.3.5 "));
    print!("{cached}");
    let installed = command_output(command("fresh-cache").args(["--offline", "install"]));
    assert!(installed.starts_with("installed xiph/ogg 1.3.5 -> "));
    print!("{installed}");
    fs::write(
        root.join("consumer.c"),
        r#"
#include <ogg/ogg.h>
#include <stdio.h>
int main(void) {
    ogg_stream_state state;
    if (ogg_stream_init(&state, 42) || state.serialno != 42) return 1;
    if (ogg_stream_clear(&state)) return 2;
    puts("libogg stream initialized and cleared");
    return 0;
}
"#,
    )
    .unwrap();
    let prefix = root.join(".boba/prefix");
    let consumer = root.join("consumer");
    command_output(
        Command::new(toolchain.cc)
            .current_dir(root)
            .arg("-I")
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(prefix.join("lib/libogg.a"))
            .arg("-o")
            .arg(&consumer),
    );
    let output = command_output(&mut Command::new(consumer));
    assert_eq!(output.trim(), "libogg stream initialized and cleared");
    print!("{output}");
}

fn lz4_fixture(root: &Path) {
    let output = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            "120",
            LZ4_ARCHIVE,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(format!("{:x}", Sha256::digest(&output.stdout)), LZ4_SHA256);
    let upstream = Digest::of(&output.stdout);
    let mut source = tar::Archive::new(flate2::read::GzDecoder::new(output.stdout.as_slice()));
    let mut archives = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for entry in source.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().into_owned();
        if path.starts_with("lz4-1.10.0/lib") && entry.header().entry_type().is_file() {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(entry.size());
            archives.append_data(&mut header, path, &mut entry).unwrap();
        }
    }
    let recipe = format!(
        r#"
recipe = 1
[package]
name = "lz4/lz4"
version = "1.10.0"
[source]
url = "{LZ4_ARCHIVE}"
checksum = "{upstream}"
[[library]]
name = "lz4"
kind = "static"
sources = ["lib/lz4.c", "lib/lz4hc.c", "lib/lz4frame.c", "lib/xxhash.c"]
public-include-dirs = ["lib"]
[[install]]
from = "lib/lz4.h"
to = "include/lz4.h"
[[install]]
from = "lib/lz4hc.h"
to = "include/lz4hc.h"
[[install]]
from = "lib/lz4frame.h"
to = "include/lz4frame.h"
"#
    );
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(recipe.len() as u64);
    archives
        .append_data(&mut header, "lz4-1.10.0/recipe.toml", recipe.as_bytes())
        .unwrap();
    let archive = archives.into_inner().unwrap().finish().unwrap();
    let digest = Digest::of(&archive);
    fs::create_dir_all(root.join("registry/index/lz4")).unwrap();
    fs::write(root.join("registry/lz4.tar.gz"), archive).unwrap();
    fs::write(
        root.join("registry/config.toml"),
        "index = 1\nprotocol = 'boba'\nurl = 'https://lz4.fixture.invalid/'\n",
    )
    .unwrap();
    fs::write(
        root.join("registry/index/lz4/lz4.toml"),
        format!(
            r#"
[[version]]
version = "1.10.0"
checksum = "{digest}"
archive = "lz4.tar.gz"
build = {{ backend = "recipe" }}
"#
        ),
    )
    .unwrap();
    fs::write(
        root.join("boba.toml"),
        r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = { url = "registry" }
[dependencies]
"lz4/lz4" = { registry = "fixture", version = "1.10" }
"#,
    )
    .unwrap();
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
#[ignore = "requires curl, CMake, and the native and aarch64-linux-gnu GNU toolchains"]
fn cross_builds_and_installs_aarch64_zlib_and_lz4() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(&root.join("zlib"));
    lz4_fixture(&root.join("lz4"));
    fs::write(
        root.join("boba.toml"),
        r#"
[package]
name = "cross-consumer"
version = "1.0.0"
targets = ["x86_64-linux-gnu", "aarch64-linux-gnu"]
[registries]
zlib = { url = "zlib/registry" }
lz4 = { url = "lz4/registry" }
[dependencies]
"madler/zlib" = { registry = "zlib", version = "1.3" }
"lz4/lz4" = { registry = "lz4", version = "1.10" }
"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        command_output(
            Command::new(env!("CARGO_BIN_EXE_boba"))
                .current_dir(root)
                .env_remove("CC")
                .env_remove("CXX")
                .args(["--cache-dir", "cache"])
                .args(args),
        )
    };
    run(&["lock"]);
    let host = run(&["build"]);
    let target = "aarch64-linux-gnu";
    let cross = run(&["build", "--target", target]);
    print!("Host builds:\n{host}Cross builds:\n{cross}");
    assert_eq!(cross.lines().count(), 2);
    for package in ["madler/zlib", "lz4/lz4"] {
        let key = |log: &str| {
            let line = log
                .lines()
                .find(|line| line.split_whitespace().nth(1) == Some(package))
                .unwrap();
            assert!(line.starts_with("built "));
            line.split_whitespace().last().unwrap().to_owned()
        };
        assert_ne!(
            key(&host),
            key(&cross),
            "{package} reused the host build key"
        );
    }
    let installed = run(&["install", "--target", target]);
    print!("{installed}");
    for name in ["libz.a", "liblz4.a"] {
        let archive = root.join(".boba/prefix/lib").join(name);
        let members = command_output(Command::new("aarch64-linux-gnu-ar").arg("t").arg(&archive));
        assert!(!members.trim().is_empty());
        for member in members.lines() {
            let elf = Command::new("aarch64-linux-gnu-ar")
                .arg("p")
                .arg(&archive)
                .arg(member)
                .output()
                .unwrap();
            assert!(elf.status.success());
            assert_eq!(&elf.stdout[..6], b"\x7fELF\x02\x01", "{name}:{member}");
            assert_eq!(
                u16::from_le_bytes([elf.stdout[18], elf.stdout[19]]),
                183,
                "{name}:{member}"
            );
        }
        println!("{name}: all archive members have ELF e_machine AArch64");
    }
}

#[test]
#[ignore = "requires network access, curl, and a native C compiler"]
fn lz4_recipe_builds_and_links_without_cmake() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    lz4_fixture(root);
    let (toolchain, env) = native_consumer_compiler();
    let run = |args: &[&str]| {
        let output = command_output(
            Command::new(env!("CARGO_BIN_EXE_boba"))
                .current_dir(root)
                .env("CC", &toolchain.cc)
                .args(["--cache-dir", "cache"])
                .args(args),
        );
        print!("{output}");
        output
    };
    run(&["lock"]);
    assert!(run(&["build", "--compile-commands"]).starts_with("built lz4/lz4 1.10.0 "));
    assert!(run(&["build", "--compile-commands"]).starts_with("cached lz4/lz4 1.10.0 "));
    let db: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join(".boba/compile_commands.json")).unwrap())
            .unwrap();
    assert_eq!(db.len(), 4);
    for pair in db.windows(2) {
        assert!(pair[0]["file"].as_str().unwrap() < pair[1]["file"].as_str().unwrap());
    }
    assert_eq!(db[0]["arguments"][0].as_str(), toolchain.cc.to_str());
    assert!(run(&["install"]).starts_with("installed lz4/lz4 1.10.0 -> "));
    fs::write(root.join("consumer.c"), r#"
#include <lz4.h>
#include <stdio.h>
#include <string.h>
int main(void) {
    const char input[] = "boba lz4 round trip";
    char packed[128], output[sizeof input];
    int size = LZ4_compress_default(input, packed, (int)sizeof input, (int)sizeof packed);
    if (size <= 0 || LZ4_decompress_safe(packed, output, size, (int)sizeof output) != sizeof input ||
        memcmp(input, output, sizeof input) != 0)
        return 1;
    puts(LZ4_versionString());
    return 0;
}
"#).unwrap();
    let prefix = root.join(".boba/prefix");
    let out = root.join(format!("consumer{}", std::env::consts::EXE_SUFFIX));
    let mut cc = Command::new(&toolchain.cc);
    cc.current_dir(root);
    if cfg!(windows) {
        cc.envs(&env.vars)
            .env("PATH", std::env::join_paths(&env.path_dirs).unwrap());
    }
    if toolchain.target.env == boba_core::Env::Msvc {
        cc.args(["/nologo", "/MD", "/I"])
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(prefix.join("lib/lz4.lib"))
            .arg(format!("/Fe{}", out.display()));
    } else {
        cc.arg("-I")
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(prefix.join("lib/liblz4.a"))
            .arg("-o")
            .arg(&out);
    }
    command_output(&mut cc);
    let version = run_consumer(&mut Command::new(out), &prefix);
    assert_eq!(version.trim(), "1.10.0");
    print!("consumer LZ4_versionString(): {version}");
}
