use std::{fs, path::Path, process::Command};

use dorn_core::Digest;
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
        format!("index = 1\nprotocol = 'dorn'\nurl = '{url}'\n"),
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
        root.join("dorn.toml"),
        format!(
            r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = {{ protocol = "dorn", url = "{url}", index = "registry" }}
[dependencies]
"madler/zlib" = {{ registry = "fixture", version = "1.3" }}
"#
        ),
    )
    .unwrap();
    digest
}

fn cas_objects(cas: &dorn_cas::LocalCas) -> Vec<Digest> {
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

fn native_consumer_compiler() -> (dorn_toolchain::Toolchain, dorn_toolchain::ProbeEnv) {
    let env = dorn_toolchain::ProbeEnv::from_process();
    let target = dorn_core::Target::host();
    let toolchain = dorn_toolchain::detect(&env)
        .0
        .into_iter()
        .filter(|tc| tc.target == target)
        .min_by_key(|tc| cfg!(windows) && tc.runtime.is_none())
        .expect("native compiler");
    let env = dorn_toolchain::msvc_build_env(env, &toolchain).unwrap();
    (toolchain, env)
}

#[cfg(windows)]
#[test]
#[ignore = "requires native MSVC and MSBuild"]
fn msbuild_installs_a_dll_and_links_a_consumer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let registry = root.join("registry");
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (path, contents) in [
        (
            "probe.vcxproj",
            r#"<Project DefaultTargets="Build" xmlns="http://schemas.microsoft.com/developer/msbuild/2003">
  <ItemGroup Label="ProjectConfigurations">
    <ProjectConfiguration Include="Release|x64"><Configuration>Release</Configuration><Platform>x64</Platform></ProjectConfiguration>
    <ProjectConfiguration Include="Release|ARM64"><Configuration>Release</Configuration><Platform>ARM64</Platform></ProjectConfiguration>
  </ItemGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.Default.props" />
  <PropertyGroup Label="Configuration">
    <ConfigurationType>DynamicLibrary</ConfigurationType>
    <PlatformToolset>v143</PlatformToolset>
  </PropertyGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.props" />
  <ItemGroup><ClCompile Include="probe.c" /></ItemGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.targets" />
</Project>"#,
        ),
        (
            "probe.c",
            "__declspec(dllexport) int probe(void) { return 42; }",
        ),
        ("probe.h", "__declspec(dllimport) int probe(void);"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        archive
            .append_data(&mut header, path, contents.as_bytes())
            .unwrap();
    }
    let archive = archive.into_inner().unwrap().finish().unwrap();
    let digest = Digest::of(&archive);
    fs::create_dir_all(registry.join("index")).unwrap();
    fs::write(registry.join("probe.tar.gz"), archive).unwrap();
    fs::write(
        registry.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://msbuild.fixture.invalid/'\n",
    )
    .unwrap();
    fs::write(
        registry.join("index/probe.toml"),
        format!(
            r#"
[[version]]
version = "1.0.0"
checksum = "{digest}"
archive = "probe.tar.gz"
[version.build]
backend = "msbuild"
[version.build.options]
"msbuild.project" = "probe.vcxproj"
"msbuild.artifact.bin/probe.dll" = "probe.dll"
"msbuild.artifact.lib/probe.lib" = "probe.lib"
"msbuild.header.include/probe.h" = "probe.h"
"#
        ),
    )
    .unwrap();
    fs::write(
        root.join("dorn.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{}']\n\
         [registries.fixture]\nurl = 'registry'\n\
         [dependencies]\nprobe = {{ registry = 'fixture', version = '1' }}\n",
            dorn_core::Target::host()
        ),
    )
    .unwrap();

    let env = dorn_toolchain::ProbeEnv::from_process();
    let (toolchains, _) = dorn_toolchain::detect(&env);
    let clang_cl = toolchains
        .iter()
        .find(|tc| {
            tc.target == dorn_core::Target::host()
                && tc.compiler.family == dorn_abi::CompilerFamily::ClangCl
        })
        .map(|tc| tc.cc.clone());
    let toolchain = toolchains
        .into_iter()
        .find(|tc| {
            tc.target == dorn_core::Target::host()
                && tc.compiler.family == dorn_abi::CompilerFamily::Msvc
                && tc.runtime.is_some()
        })
        .expect("native MSVC compiler");
    let env = dorn_toolchain::msvc_build_env(env, &toolchain).unwrap();
    if let Some(clang_cl) = clang_cl {
        let clang_lock = command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .env("CC", &clang_cl)
                .args(["--cache-dir", "cache", "--offline", "lock"]),
        );
        let clang_install = Command::new(env!("CARGO_BIN_EXE_dorn"))
            .current_dir(root)
            .env("CC", clang_cl)
            .args(["--cache-dir", "cache", "--offline", "install"])
            .output()
            .unwrap();
        assert!(!clang_install.status.success());
        let unsupported = "MSBuild with clang-cl is not supported";
        let stderr = String::from_utf8_lossy(&clang_install.stderr);
        assert!(
            clang_lock.contains(unsupported) && stderr.contains(unsupported),
            "lock: {clang_lock}\ninstall: {stderr}"
        );
        println!("lock and install both rejected MSBuild with clang-cl");
        fs::remove_file(root.join("dorn.lock")).unwrap();
    }
    for subcommand in ["lock", "install"] {
        command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .env("CC", &toolchain.cc)
                .args(["--cache-dir", "cache", "--offline", subcommand]),
        );
    }

    fs::write(
        root.join("main.c"),
        "#include <probe.h>\nint main(void) { return probe() != 42; }\n",
    )
    .unwrap();
    command_output(
        Command::new(&toolchain.cc)
            .current_dir(root)
            .envs(&env.vars)
            .env("PATH", std::env::join_paths(&env.path_dirs).unwrap())
            .args([
                "/nologo",
                "/MD",
                "/I.dorn/prefix/include",
                "main.c",
                ".dorn/prefix/lib/probe.lib",
                "/Fe:consumer.exe",
            ]),
    );
    run_consumer(
        &mut Command::new(root.join("consumer.exe")),
        &root.join(".dorn/prefix"),
    );
}

#[cfg(target_os = "macos")]
fn assert_dylib_paths(prefix: &Path, name: &str) {
    let library = prefix.join("lib").join(name);
    let id = command_output(Command::new("otool").arg("-D").arg(&library));
    assert_eq!(
        id.lines().nth(1).unwrap().strip_prefix("@rpath/"),
        Some(name),
        "{id}"
    );
    let commands = command_output(Command::new("otool").arg("-l").arg(&library));
    assert!(
        commands.contains("path @loader_path/../lib (offset "),
        "{commands}"
    );
    println!("{name} has an @rpath install name and an @loader_path-relative rpath");
    assert_macho_paths(&library);
}

#[cfg(target_os = "macos")]
fn assert_macho_paths(image: &Path) {
    let loads = command_output(Command::new("otool").arg("-L").arg(image));
    let commands = command_output(Command::new("otool").arg("-l").arg(image));
    let mut paths = Vec::new();
    for line in loads.lines().skip(1).map(str::trim) {
        paths.push(line.split_once(" (compatibility version ").unwrap().0);
    }
    for line in commands.lines().map(str::trim) {
        if let Some((path, _)) = line
            .strip_prefix("path ")
            .or_else(|| line.strip_prefix("name "))
            .and_then(|line| line.rsplit_once(" (offset "))
        {
            paths.push(path);
        }
    }
    let name = image.file_name().unwrap().to_string_lossy();
    assert!(!paths.is_empty(), "{name}: {loads}");
    for path in &paths {
        assert!(
            [
                "@rpath/",
                "@loader_path/",
                "@executable_path/",
                "/usr/lib/",
                "/System/Library/"
            ]
            .iter()
            .any(|prefix| path.starts_with(prefix)),
            "{name}: unexpected Mach-O load path {path}"
        );
    }
    paths.sort_unstable();
    paths.dedup();
    println!("otool -L/-l {name}: {}", paths.join(", "));
    command_output(Command::new("codesign").arg("-v").arg(image));
    println!("codesign -v {name}: OK");
}

fn compile_consumer(root: &Path, prefix: &Path, shared: bool, dll_dir: Option<&Path>) {
    fs::write(root.join("CMakeLists.txt"), r#"
cmake_minimum_required(VERSION 3.24)
project(zlib_consumer C)
find_package(ZLIB REQUIRED)
file(REAL_PATH "${CMAKE_PREFIX_PATH}" dorn_prefix)
file(REAL_PATH "${ZLIB_LIBRARY_RELEASE}" zlib_library)
cmake_path(IS_PREFIX dorn_prefix "${zlib_library}" NORMALIZE installed_zlib)
if(NOT installed_zlib)
  message(FATAL_ERROR "ZLIB must be linked from the Dorn prefix: ${ZLIB_LIBRARY_RELEASE}")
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
    const unsigned char input[] = "dorn zlib round trip";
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
    consumer
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("DYLD_LIBRARY_PATH")
        .env_remove("DYLD_FALLBACK_LIBRARY_PATH");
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_dorn"));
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
            "dorn {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        print!("{stdout}");
        stdout
    };
    run(&["lock"]);
    run(&["fetch"]);
    let cas = dorn_cas::LocalCas::open(temp.path().join("cache/cas")).unwrap();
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
    let prefix = temp.path().join(".dorn/prefix");
    assert!(
        prefix
            .join(".dorn/receipts/madler__zlib-1.3.1.toml")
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
            Command::new(env!("CARGO_BIN_EXE_dorn"))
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
    let prefix = root.join(".dorn/prefix");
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
#[ignore = "requires network access, curl, CMake, and a native C compiler"]
fn zlib_shared_library_is_relocatable() {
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
                Command::new(env!("CARGO_BIN_EXE_dorn"))
                    .current_dir(root)
                    .args(["--cache-dir", "cache"])
                    .args(args)
            )
        );
    };
    run(&["install"]);
    assert!(root.join("dorn.lock").is_file());
    let prefix = root.join(".dorn/prefix");
    #[cfg(target_os = "linux")]
    {
        let library = prefix.join("lib/libz.so");
        assert!(library.is_file());
        let cas = dorn_cas::LocalCas::open(root.join("cache/cas")).unwrap();
        let artifact = dorn_cache::ArtifactManifest::capture(&cas, &prefix).unwrap();
        assert!(
            !artifact
                .files
                .iter()
                .find(|file| file.path == "lib/libz.so")
                .unwrap()
                .needs_relocation
        );
        println!("zlib shared library has an origin-relative RUNPATH");
    }
    #[cfg(target_os = "macos")]
    assert_dylib_paths(&prefix, "libz.dylib");
    compile_consumer(root, &prefix, true, None);
    run(&["install", "--verify"]);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
#[ignore = "requires network access, curl, CMake, and the macOS SDK"]
fn zlib_macos_targets_build_distinct_architectures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    let run = |args: &[&str]| {
        let output = command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .env_remove("CC")
                .env_remove("CXX")
                .args(["--cache-dir", "cache"])
                .args(args),
        );
        print!("{output}");
        output
    };
    run(&["lock"]);

    let keys = [("aarch64-macos", "arm64"), ("x86_64-macos", "x86_64")].map(|(target, arch)| {
        let output = run(&["--target", target, "build"]);
        let short_key = output
            .strip_prefix("built madler/zlib 1.3.1 ")
            .unwrap()
            .trim();
        assert_eq!(short_key.len(), 12);
        assert_eq!(
            run(&["--target", target, "build"]),
            format!("cached madler/zlib 1.3.1 {short_key}\n")
        );
        let build = fs::read_dir(root.join("cache/build"))
            .unwrap()
            .map(|entry| entry.unwrap())
            .find(|entry| entry.file_name().to_string_lossy().starts_with(short_key))
            .unwrap();
        let library = build.path().join("install/lib/libz.dylib");
        let platform = fs::read_dir(build.path().join("build/CMakeFiles"))
            .unwrap()
            .filter_map(Result::ok)
            .find_map(|entry| fs::read_to_string(entry.path().join("CMakeSystem.cmake")).ok())
            .unwrap();
        let cross = if arch == "x86_64" { "TRUE" } else { "FALSE" };
        assert!(
            platform.contains(&format!("set(CMAKE_CROSSCOMPILING \"{cross}\")")),
            "{platform}"
        );
        assert!(
            platform.contains(&format!("set(CMAKE_SYSTEM_PROCESSOR \"{arch}\")")),
            "{platform}"
        );
        let actual = command_output(Command::new("lipo").arg("-archs").arg(library));
        assert_eq!(actual.trim(), arch);
        let key = build.file_name();
        println!(
            "{target}: lipo -archs = {}; build key = {}",
            actual.trim(),
            key.to_string_lossy()
        );
        key
    });
    assert_ne!(keys[0], keys[1]);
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
        "index = 1\nprotocol = 'dorn'\nurl = 'https://inih.fixture.invalid/'\n",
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
        root.join("dorn.toml"),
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
    let compiler = if cfg!(target_os = "macos") && toolchain.apple_sdk.is_some() {
        Path::new("/usr/bin/clang")
    } else {
        &toolchain.cc
    };
    let run = |args: &[&str]| {
        let output = command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .env("CC", compiler)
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
    let prefix = root.join(".dorn/prefix");
    let out = root.join(format!("consumer{}", std::env::consts::EXE_SUFFIX));
    let mut cc = Command::new(compiler);
    cc.current_dir(root);
    if cfg!(windows) {
        cc.envs(&env.vars)
            .env("PATH", std::env::join_paths(&env.path_dirs).unwrap());
    }
    if toolchain.target.env == dorn_core::Env::Msvc {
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

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires Meson, Ninja, and the macOS SDK"]
fn meson_dylibs_load_from_the_installed_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let registry = root.join("registry");
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (name, contents) in [
        (
            "probe/meson.build",
            concat!(
                "project('probe', 'c', 'objc', 'objcpp', default_options: ['c_args=-DDORN_PROJECT_DEFAULT=42', 'objc_link_args=-Wl,-dead_strip'])\n",
                "message('Dorn Meson host CPU: ' + host_machine.cpu_family())\n",
                "if meson.is_cross_build()\n",
                "  assert(not dependency('dorn-host-only', method: 'pkg-config', required: false).found(), 'host pkg-config paths leaked')\n",
                "  assert(dependency('dorn-host-only', method: 'pkg-config', native: true).found())\n",
                "endif\n",
                "assert(get_option('objc_link_args') == ['-Wl,-dead_strip'], 'project linker defaults lost')\n",
                "subdir('lib')\n",
                "library('probe', 'probe.m', 'helper.mm', link_with: base, install: true)\n",
                "extra = library('extra', 'extra.c', link_with: base, install: true, install_dir: 'plugins')\n",
                "nested = library('nested', 'extra.c', link_with: base, install: true, install_dir: 'lib/plugins')\n",
                "subdir('bin')\n",
            ),
        ),
        (
            "probe/lib/base.c",
            "int base(void) { return DORN_PROJECT_DEFAULT; }\n",
        ),
        (
            "probe/lib/meson.build",
            "base = library('base', 'base.c', install: true)\n",
        ),
        (
            "probe/bin/meson.build",
            "executable('dorn-probe', 'main.c', link_with: [base, extra], install: true)\n",
        ),
        (
            "probe/probe.m",
            "#include <TargetConditionals.h>\nint base(void); int probe(void) { return base(); }\n",
        ),
        (
            "probe/helper.mm",
            "#include <TargetConditionals.h>\nint helper() { return TARGET_CPU_X86_64; }\n",
        ),
        (
            "probe/extra.c",
            "int base(void); int extra(void) { return base(); }\n",
        ),
        (
            "probe/bin/main.c",
            "int base(void); int extra(void); int main(void) { return base() != 42 || extra() != 42; }\n",
        ),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        archive
            .append_data(&mut header, name, contents.as_bytes())
            .unwrap();
    }
    let archive = archive.into_inner().unwrap().finish().unwrap();
    let digest = Digest::of(&archive);
    fs::create_dir_all(registry.join("index/local")).unwrap();
    fs::write(registry.join("probe.tar.gz"), archive).unwrap();
    fs::write(
        registry.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://meson.fixture.invalid/'\n",
    )
    .unwrap();
    fs::write(
        registry.join("index/local/probe.toml"),
        format!(
            r#"
[[version]]
version = "1.0.0"
checksum = "{digest}"
archive = "probe.tar.gz"
build = {{ backend = "meson", options = {{ shared = "ON", "meson.c_link_args" = """['-Wl,-dead_strip', '-DDORN_QUOTED=\\'x\\'']""", "meson.objcpp_link_args" = "-Wl,-dead_strip" }} }}
"#
        ),
    )
    .unwrap();
    fs::write(
        root.join("dorn.toml"),
        r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = { url = "registry" }
[dependencies]
"local/probe" = { registry = "fixture", version = "1" }
"#,
    )
    .unwrap();
    for args in [["lock"].as_slice(), ["install"].as_slice()] {
        print!(
            "{}",
            command_output(
                Command::new(env!("CARGO_BIN_EXE_dorn"))
                    .current_dir(root)
                    .env_remove("CC")
                    .env_remove("CXX")
                    .env("SDKROOT", root.join("not-the-selected.sdk"))
                    .args(["--cache-dir", "cache"])
                    .args(args)
            )
        );
    }
    let prefix = root.join(".dorn/prefix");
    assert_dylib_paths(&prefix, "libbase.dylib");
    assert_dylib_paths(&prefix, "libprobe.dylib");
    let nested = prefix.join("lib/plugins/libnested.dylib");
    let commands = command_output(Command::new("otool").arg("-l").arg(&nested));
    assert!(
        commands.contains("path @loader_path/.. (offset "),
        "{commands}"
    );
    assert!(
        !commands.contains("path @loader_path/../lib (offset "),
        "{commands}"
    );
    assert_macho_paths(&nested);
    let plugin = prefix.join("plugins/libextra.dylib");
    assert_macho_paths(&plugin);
    let id = command_output(Command::new("otool").arg("-D").arg(&plugin));
    assert_eq!(
        id.lines().nth(1),
        Some("@rpath/plugins/libextra.dylib"),
        "{id}"
    );
    let probe = prefix.join("lib/libprobe.dylib");
    let loads = command_output(Command::new("otool").arg("-L").arg(&probe));
    assert!(loads.contains("@rpath/libbase.dylib"), "{loads}");
    fs::write(root.join("consumer.c"), "#include <stdio.h>\nint probe(void); int main(void) { int value = probe(); printf(\"Meson shared consumer: %d\\n\", value); return value != 42; }").unwrap();
    command_output(
        Command::new("xcrun")
            .current_dir(root)
            .args(["--sdk", "macosx", "clang", "consumer.c"])
            .arg(probe)
            .args(["-Wl,-rpath,@loader_path/.dorn/prefix/lib", "-o", "consumer"]),
    );
    let loads = command_output(
        Command::new("otool")
            .current_dir(root)
            .args(["-L", "consumer"]),
    );
    assert!(loads.contains("@rpath/libprobe.dylib"), "{loads}");
    let cc = root.join("SDK's clang");
    let clang = command_output(Command::new("xcrun").args(["--sdk", "macosx", "--find", "clang"]));
    let sdk = command_output(Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-path"]));
    std::os::unix::fs::symlink(clang.trim(), &cc).unwrap();
    let quoted = command_output(
        Command::new(env!("CARGO_BIN_EXE_dorn"))
            .current_dir(root)
            .env("CC", &cc)
            .env_remove("CXX")
            .env("SDKROOT", sdk.trim())
            .env("MACOSX_DEPLOYMENT_TARGET", "12.3")
            .args(["--cache-dir", "quoted-cache", "build"]),
    );
    assert!(quoted.starts_with("built local/probe 1.0.0 "), "{quoted}");
    let build = fs::read_dir(root.join("quoted-cache/build"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let ninja = fs::read_to_string(build.join("build/build.ninja")).unwrap();
    assert!(ninja.contains("SDK'\"'\"'s$ clang"), "{ninja}");
    println!(
        "Meson built with compiler {}",
        cc.file_name().unwrap().to_string_lossy()
    );
    #[cfg(target_arch = "aarch64")]
    {
        use std::os::unix::fs::PermissionsExt;
        let pkg_config = root.join("pkg-config");
        fs::write(
            &pkg_config,
            "#!/bin/sh\ncase \"$1\" in\n--version) echo 1.0;;\n*) case \"${PKG_CONFIG_PATH-}:${PKG_CONFIG_LIBDIR-default-search-path}\" in\n*homebrew*|*default-search-path*) test \"$1\" != --modversion || echo 1.0;;\n*) exit 1;;\nesac;;\nesac\n",
        ).unwrap();
        fs::set_permissions(pkg_config, fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(root.to_path_buf())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let output = command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .env_remove("CC")
                .env_remove("CXX")
                .env("PATH", path)
                .env("PKG_CONFIG_PATH", "/opt/homebrew/share/pkgconfig")
                .env("PKG_CONFIG_LIBDIR", "/opt/homebrew/lib/pkgconfig")
                .env_remove("PKG_CONFIG_PATH_FOR_BUILD")
                .args(["--cache-dir", "cache", "--target", "x86_64-macos", "build"]),
        );
        let key = output
            .strip_prefix("built local/probe 1.0.0 ")
            .unwrap()
            .trim();
        let build = fs::read_dir(root.join("cache/build"))
            .unwrap()
            .map(|entry| entry.unwrap())
            .find(|entry| entry.file_name().to_string_lossy().starts_with(key))
            .unwrap()
            .path();
        let log = fs::read_to_string(build.join("build/dorn-configure.log")).unwrap();
        assert!(log.contains("Dorn Meson host CPU: x86_64"), "{log}");
        assert!(
            log.contains("Run-time dependency dorn-host-only found: NO"),
            "{log}"
        );
        let arch = command_output(
            Command::new("lipo")
                .arg("-archs")
                .arg(build.join("install/lib/libprobe.dylib")),
        );
        assert_eq!(arch.trim(), "x86_64");
        println!("Dorn Meson host CPU: x86_64; lipo -archs = {}", arch.trim());
    }
    fs::remove_dir_all(root.join("cache/build")).unwrap();
    let executable = prefix.join("bin/dorn-probe");
    assert_macho_paths(&executable);
    command_output(
        Command::new(&executable)
            .env_remove("DYLD_LIBRARY_PATH")
            .env_remove("DYLD_FALLBACK_LIBRARY_PATH"),
    );
    let output = command_output(
        Command::new(root.join("consumer"))
            .env_remove("DYLD_LIBRARY_PATH")
            .env_remove("DYLD_FALLBACK_LIBRARY_PATH"),
    );
    assert_eq!(output.trim(), "Meson shared consumer: 42");
    print!("{output}");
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
        "index = 1\nprotocol = 'dorn'\nurl = 'https://ogg.fixture.invalid/'\n",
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
        root.join("dorn.toml"),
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
    let mut env = dorn_toolchain::ProbeEnv::from_process();
    if cfg!(target_os = "macos") {
        for name in ["CC", "CXX", "MACOSX_DEPLOYMENT_TARGET"] {
            env.vars.remove(name);
        }
    }
    let toolchain = dorn_toolchain::detect(&env)
        .0
        .into_iter()
        .find(|tc| tc.target == dorn_core::Target::host())
        .expect("native compiler");
    let command = |cache: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dorn"));
        cmd.current_dir(root).args(["--cache-dir", cache]);
        if cfg!(target_os = "macos") {
            cmd.env_remove("CC")
                .env_remove("CXX")
                .env_remove("MACOSX_DEPLOYMENT_TARGET");
        } else {
            cmd.env("CC", &toolchain.cc);
        }
        cmd
    };
    command_output(command("cache").arg("lock"));
    let built = command_output(command("cache").arg("build"));
    assert!(built.starts_with("built xiph/ogg 1.3.5 "));
    print!("{built}");
    let shard = fs::read_dir(root.join("cache/binary-cache/index-v1"))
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
    let prefix = root.join(".dorn/prefix");
    let consumer = root.join("consumer");
    let mut cc = Command::new(&toolchain.cc);
    #[cfg(target_os = "macos")]
    {
        let sdk = toolchain.apple_sdk.as_ref().unwrap();
        cc.arg("-isysroot").arg(&sdk.path);
        let archive = prefix.join("lib/libogg.a");
        let commands = command_output(Command::new("otool").arg("-l").arg(&archive));
        let mins: Vec<_> = commands
            .lines()
            .filter_map(|line| {
                let (field, value) = line.trim().split_once(char::is_whitespace)?;
                (field == "minos").then(|| dorn_toolchain::macos_version(value))
            })
            .collect();
        assert!(
            !mins.is_empty()
                && mins
                    .iter()
                    .all(|min| min.as_ref() == Some(&sdk.deployment_target)),
            "{commands}"
        );
        println!(
            "libogg.a: SDK default deployment minimum {}",
            sdk.deployment_target
        );
    }
    command_output(
        cc.current_dir(root)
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

const LZ4_CONSUMER: &str = r#"
#include <lz4.h>
#include <stdio.h>
#include <string.h>
int main(void) {
    const char input[] = "dorn lz4 round trip";
    char packed[128], output[sizeof input];
    int size = LZ4_compress_default(input, packed, (int)sizeof input, (int)sizeof packed);
    if (size <= 0 || LZ4_decompress_safe(packed, output, size, (int)sizeof output) != sizeof input ||
        memcmp(input, output, sizeof input) != 0)
        return 1;
    puts(LZ4_versionString());
    return 0;
}
"#;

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
    let kind = if cfg!(target_os = "macos") {
        "shared"
    } else {
        "static"
    };
    let mut recipe = format!(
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
kind = "{kind}"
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
    if cfg!(target_os = "macos") {
        recipe.push_str(
            "\n[[executable]]\nname = 'lz4-consumer'\nsources = ['consumer.c']\ninclude-dirs = ['lib']\nlink = ['lz4']\n",
        );
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(LZ4_CONSUMER.len() as u64);
        archives
            .append_data(
                &mut header,
                "lz4-1.10.0/consumer.c",
                LZ4_CONSUMER.as_bytes(),
            )
            .unwrap();
    }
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
        "index = 1\nprotocol = 'dorn'\nurl = 'https://lz4.fixture.invalid/'\n",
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
        root.join("dorn.toml"),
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
#[ignore = "requires curl, CMake 3.23+, and the native and aarch64-linux-gnu GNU toolchains"]
fn cross_builds_and_installs_aarch64_zlib_and_lz4() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(&root.join("zlib"));
    lz4_fixture(&root.join("lz4"));
    fs::write(
        root.join("dorn.toml"),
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
            Command::new(env!("CARGO_BIN_EXE_dorn"))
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
    let cross = run(&["build", "--target", target, "--compile-commands"]);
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
    let ide = root.join(".dorn/targets").join(target);
    let prefix = ide.join("prefix");
    let host_prefix = root.join(".dorn/prefix");
    assert!(!host_prefix.exists());
    print!("{}", run(&["install"]));
    for name in ["libz.a", "liblz4.a"] {
        assert!(host_prefix.join("lib").join(name).is_file());
        let archive = prefix.join("lib").join(name);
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
    let db: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(ide.join("compile_commands.json")).unwrap()).unwrap();
    assert!(!db.is_empty());
    assert!(!root.join(".dorn/compile_commands.json").exists());
    let flags = fs::read_to_string(ide.join("compile_flags.txt")).unwrap();
    assert!(flags.starts_with("--target=aarch64-linux-gnu\n"), "{flags}");
    assert!(flags.contains("-isystem\n"), "{flags}");
    assert!(flags.ends_with(&format!("-I\n{}\n", prefix.join("include").display())));
    let toolchain = fs::read_to_string(ide.join("toolchain.cmake")).unwrap();
    assert!(toolchain.contains(&format!(
        "set(CMAKE_FIND_ROOT_PATH [[{}]])",
        prefix.display()
    )));
    fs::write(root.join("consumer.c"), LZ4_CONSUMER).unwrap();
    fs::write(
        root.join("CMakeLists.txt"),
        "cmake_minimum_required(VERSION 3.23)\nproject(consumer C)\nfind_package(ZLIB REQUIRED)\nfind_library(LZ4 lz4 REQUIRED)\nfind_path(LZ4_INCLUDE lz4.h REQUIRED)\nadd_executable(consumer consumer.c)\ntarget_include_directories(consumer PRIVATE ${LZ4_INCLUDE})\ntarget_link_libraries(consumer PRIVATE ${LZ4} ZLIB::ZLIB)\n",
    )
    .unwrap();
    fs::write(
        root.join("CMakeUserPresets.json"),
        r#"{"version": 4, "include": [".dorn/CMakePresets.json"]}"#,
    )
    .unwrap();
    let preset = format!("dorn-{target}");
    // The old preset directory can still cache a library path in the shared prefix.
    command_output(
        Command::new("cmake")
            .current_dir(root)
            .args(["--preset", &preset, "-B"])
            .arg(root.join("build").join(&preset))
            .arg(format!(
                "-DLZ4:FILEPATH={}",
                host_prefix.join("lib/liblz4.a").display()
            )),
    );
    print!(
        "{}",
        command_output(
            Command::new("cmake")
                .current_dir(root)
                .args(["--preset", &preset])
        )
    );
    let presets: serde_json::Value =
        serde_json::from_slice(&fs::read(ide.join("CMakePresets.json")).unwrap()).unwrap();
    let build = root.join(
        presets["configurePresets"][0]["binaryDir"]
            .as_str()
            .unwrap()
            .strip_prefix("${sourceDir}/")
            .unwrap(),
    );
    command_output(Command::new("cmake").arg("--build").arg(&build));
    let elf = fs::read(build.join("consumer")).unwrap();
    assert_eq!(u16::from_le_bytes([elf[18], elf[19]]), 183);
    let consumer_db = fs::read_to_string(build.join("compile_commands.json")).unwrap();
    assert!(
        consumer_db.contains("aarch64-linux-gnu-gcc"),
        "{consumer_db}"
    );
    assert!(
        consumer_db.contains(prefix.join("include").to_str().unwrap()),
        "{consumer_db}"
    );
    println!("consumer configured from {preset} links AArch64 zlib and LZ4");
    run(&["install", "--verify", "--target", target]);
    run(&["uninstall", "--target", target, "madler/zlib"]);
    assert!(!prefix.join("lib/libz.a").exists());
    assert!(host_prefix.join("lib/libz.a").is_file());
}

#[test]
#[ignore = "requires network access, curl, and a native C compiler"]
fn lz4_recipe_builds_and_links_without_cmake() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    lz4_fixture(root);
    #[cfg(not(target_os = "macos"))]
    let (toolchain, env) = native_consumer_compiler();
    #[cfg(target_os = "macos")]
    let (toolchain, env) = {
        let mut env = dorn_toolchain::ProbeEnv::from_process();
        if cfg!(target_os = "macos") {
            env.vars.remove("CC");
            env.vars.remove("CXX");
            env.vars
                .insert("MACOSX_DEPLOYMENT_TARGET".into(), "12.3".into());
        }
        let toolchain = dorn_toolchain::detect(&env)
            .0
            .into_iter()
            .find(|tc| tc.target == dorn_core::Target::host())
            .expect("native compiler");
        (toolchain, env)
    };
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_dorn"));
        cmd.current_dir(root);
        if cfg!(target_os = "macos") {
            cmd.env_remove("CC")
                .env_remove("CXX")
                .env("SDKROOT", root.join("not-the-selected.sdk"))
                .env("MACOSX_DEPLOYMENT_TARGET", "12.3");
        } else {
            cmd.env("CC", &toolchain.cc);
        }
        let output = command_output(cmd.args(["--cache-dir", "cache"]).args(args));
        print!("{output}");
        output
    };
    run(&["lock"]);
    assert!(run(&["build", "--compile-commands"]).starts_with("built lz4/lz4 1.10.0 "));
    assert!(run(&["build", "--compile-commands"]).starts_with("cached lz4/lz4 1.10.0 "));
    let db: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(root.join(".dorn/compile_commands.json")).unwrap())
            .unwrap();
    assert_eq!(db.len(), if cfg!(target_os = "macos") { 5 } else { 4 });
    for pair in db.windows(2) {
        assert!(pair[0]["file"].as_str().unwrap() < pair[1]["file"].as_str().unwrap());
    }
    assert_eq!(db[0]["arguments"][0].as_str(), toolchain.cc.to_str());
    assert!(run(&["install"]).starts_with("installed lz4/lz4 1.10.0 -> "));
    fs::write(root.join("consumer.c"), LZ4_CONSUMER).unwrap();
    let prefix = root.join(".dorn/prefix");
    let out = root.join(format!("consumer{}", std::env::consts::EXE_SUFFIX));
    let mut cc = Command::new(&toolchain.cc);
    cc.current_dir(root);
    if cfg!(windows) {
        cc.envs(&env.vars)
            .env("PATH", std::env::join_paths(&env.path_dirs).unwrap());
    }
    if toolchain.target.env == dorn_core::Env::Msvc {
        cc.args(["/nologo", "/MD", "/I"])
            .arg(prefix.join("include"))
            .arg("consumer.c")
            .arg(prefix.join("lib/lz4.lib"))
            .arg(format!("/Fe{}", out.display()));
    } else {
        cc.arg("-I").arg(prefix.join("include")).arg("consumer.c");
        if cfg!(target_os = "macos") {
            cc.arg("-isysroot")
                .arg(&toolchain.apple_sdk.as_ref().unwrap().path)
                .arg(prefix.join("lib/liblz4.dylib"))
                .arg("-Wl,-rpath,@loader_path/.dorn/prefix/lib");
        } else {
            cc.arg(prefix.join("lib/liblz4.a"));
        }
        cc.arg("-o").arg(&out);
    }
    command_output(&mut cc);
    #[cfg(target_os = "macos")]
    {
        assert_dylib_paths(&prefix, "liblz4.dylib");
        let sdk = toolchain
            .apple_sdk
            .as_ref()
            .expect("SDK-backed Apple compiler");
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x86_64"
        };
        for entry in &db {
            let args: Vec<_> = entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap())
                .collect();
            assert!(
                args.windows(2).any(|pair| pair == ["-arch", arch]),
                "{args:?}"
            );
            assert!(args.contains(&"-mmacosx-version-min=12.3.0"), "{args:?}");
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["-isysroot", sdk.path.to_str().unwrap()]),
                "{args:?}"
            );
        }
        println!(
            "LZ4 compile flags: -arch {arch} -mmacosx-version-min=12.3.0 -isysroot {}",
            sdk.path.display()
        );
        for file in ["lib/liblz4.dylib", "bin/lz4-consumer"] {
            let image = prefix.join(file);
            if file.starts_with("bin/") {
                assert_macho_paths(&image);
            }
            let actual = command_output(Command::new("lipo").arg("-archs").arg(&image));
            assert_eq!(actual.trim(), arch);
            let version = command_output(
                Command::new("xcrun")
                    .args(["vtool", "-show-build"])
                    .arg(&image),
            );
            assert!(
                version.lines().any(|line| line.trim() == "minos 12.3"),
                "{version}"
            );
            assert!(
                version.lines().any(|line| line
                    .trim()
                    .strip_prefix("sdk ")
                    .and_then(dorn_toolchain::macos_version)
                    .as_ref()
                    == Some(&sdk.version)),
                "{version}"
            );
            println!(
                "{file}: architecture {arch}, min macOS 12.3, SDK {}",
                sdk.version
            );
        }
        fs::remove_dir_all(root.join("cache/build")).unwrap();
        let cas = dorn_cas::LocalCas::open(root.join("cache/cas")).unwrap();
        let artifact = dorn_cache::ArtifactManifest::capture(&cas, &prefix).unwrap();
        for path in ["lib/liblz4.dylib", "bin/lz4-consumer"] {
            assert!(
                !artifact
                    .files
                    .iter()
                    .find(|file| file.path == path)
                    .unwrap()
                    .needs_relocation
            );
        }
        let installed = command_output(&mut Command::new(prefix.join("bin/lz4-consumer")));
        assert_eq!(installed.trim(), "1.10.0");
        print!("installed lz4-consumer: {installed}");
    }
    let version = run_consumer(&mut Command::new(out), &prefix);
    assert_eq!(version.trim(), "1.10.0");
    print!("consumer LZ4_versionString(): {version}");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires native GCC/G++, Clang/Clang++, and readelf"]
fn elf_recipe_shared_libraries_load_from_a_relocated_prefix() {
    use dorn_cache::BinaryCache;

    let env = dorn_toolchain::ProbeEnv::from_process();
    let compiler_path = |name: &str| {
        env.find_program(Path::new(name)).unwrap_or_else(|| {
            panic!("{name} is required for the ELF recipe test but was not found on PATH")
        })
    };
    for (cc, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        let (cc_path, cxx_path) = (compiler_path(cc), compiler_path(cxx));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let registry = root.join("registry");
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::default(),
        ));
        for (path, contents) in [
            (
                "probe/recipe.toml",
                r#"
recipe = 1
[package]
name = "local/probe"
version = "1.0.0"
[source]
url = "https://recipe.fixture.invalid/probe.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
[[library]]
name = "cpp"
kind = "shared"
sources = ["value.cpp"]
cxx-standard = "c++17"
[[library]]
name = "probe"
kind = "shared"
sources = ["probe.c"]
link = ["cpp"]
[[executable]]
name = "consumer"
sources = ["main.c"]
link = ["probe"]
"#,
            ),
            (
                "probe/value.cpp",
                concat!(
                    "#include <string>\n",
                    "int bias = 2;\n",
                    "extern \"C\" int cpp_value(const char *s) { return std::stoi(s) + bias; }\n",
                ),
            ),
            (
                "probe/probe.c",
                "int cpp_value(const char *); int probe(void) { return cpp_value(\"40\"); }\n",
            ),
            (
                "probe/main.c",
                "#include <stdio.h>\nint probe(void); int main(void) { printf(\"%d\\n\", probe()); }\n",
            ),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(contents.len() as u64);
            archive
                .append_data(&mut header, path, contents.as_bytes())
                .unwrap();
        }
        let archive = archive.into_inner().unwrap().finish().unwrap();
        let digest = Digest::of(&archive);
        fs::create_dir_all(registry.join("index/local")).unwrap();
        fs::write(registry.join("probe.tar.gz"), archive).unwrap();
        fs::write(
            registry.join("config.toml"),
            "index = 1\nprotocol = 'dorn'\nurl = 'https://recipe.fixture.invalid/'\n",
        )
        .unwrap();
        fs::write(
            registry.join("index/local/probe.toml"),
            format!(
                r#"
[[version]]
version = "1.0.0"
checksum = "{digest}"
archive = "probe.tar.gz"
build = {{ backend = "recipe" }}
"#
            ),
        )
        .unwrap();
        fs::write(
            root.join("dorn.toml"),
            r#"
[package]
name = "consumer"
version = "1.0.0"
[registries]
fixture = { url = "registry" }
[dependencies]
"local/probe" = { registry = "fixture", version = "1" }
"#,
        )
        .unwrap();

        let run = |args: &[&str]| {
            command_output(
                Command::new(env!("CARGO_BIN_EXE_dorn"))
                    .current_dir(root)
                    .env("CC", &cc_path)
                    .env("CXX", &cxx_path)
                    .env_remove("CXXFLAGS")
                    .env_remove("LD_LIBRARY_PATH")
                    .env_remove("LD_PRELOAD")
                    .args(["--cache-dir", "cache", "--offline"])
                    .args(args),
            )
        };
        run(&["lock"]);
        assert!(run(&["build", "--compile-commands"]).starts_with("built local/probe 1.0.0 "));
        let db: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(root.join(".dorn/compile_commands.json")).unwrap())
                .unwrap();
        assert_eq!(db.len(), 3);
        for (entry, (source, compiler)) in db.iter().zip([
            ("main.c", &cc_path),
            ("probe.c", &cc_path),
            ("value.cpp", &cxx_path),
        ]) {
            assert!(Path::new(entry["file"].as_str().unwrap()).ends_with(source));
            let args = entry["arguments"].as_array().unwrap();
            assert_eq!(Path::new(args[0].as_str().unwrap()), compiler);
            assert!(args.iter().any(|arg| arg == "-fPIC"), "{args:?}");
            if compiler == &cxx_path {
                assert!(args.iter().any(|arg| arg == "-std=c++17"), "{args:?}");
            }
        }

        let build_root = root.join("cache/build");
        let mut builds = fs::read_dir(&build_root).unwrap();
        let key = builds.next().unwrap().unwrap().file_name();
        assert!(builds.next().is_none());
        let key = key.to_str().unwrap().parse().unwrap();
        let cas = dorn_cas::LocalCas::open(root.join("cache/cas")).unwrap();
        let artifact = dorn_cache::LocalBinaryCache {
            root: root.join("cache/binary-cache"),
            cas: &cas,
        }
        .lookup(&key)
        .unwrap()
        .unwrap();

        assert!(run(&["install"]).starts_with("installed local/probe 1.0.0 -> "));
        let relocated = root.join("relocated");
        fs::rename(root.join(".dorn/prefix"), &relocated).unwrap();
        fs::remove_dir_all(&build_root).unwrap();
        let receipt: dorn_install::InstallReceipt = toml::from_str(
            &fs::read_to_string(relocated.join(".dorn/receipts/local__probe-1.0.0.toml")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt.files.len(), 3);
        assert_eq!(artifact.files.len(), 3);
        for (path, runpath, needed) in [
            ("lib/libcpp.so", "$ORIGIN", "libstdc++.so.6"),
            ("lib/libprobe.so", "$ORIGIN", "libcpp.so"),
            ("bin/consumer", "$ORIGIN/../lib", "libprobe.so"),
        ] {
            let image = relocated.join(path);
            let metadata = command_output(Command::new("readelf").args(["-W", "-d"]).arg(&image));
            assert!(
                metadata
                    .lines()
                    .any(|line| line.contains("(RUNPATH)")
                        && line.ends_with(&format!("[{runpath}]"))),
                "{metadata}"
            );
            assert!(!metadata.contains("(RPATH)"), "{metadata}");
            if path.starts_with("lib/") {
                let name = image.file_name().unwrap().to_str().unwrap();
                assert!(
                    metadata
                        .lines()
                        .any(|line| line.contains("(SONAME)")
                            && line.ends_with(&format!("[{name}]"))),
                    "{metadata}"
                );
            }
            let names: Vec<_> = metadata
                .lines()
                .filter(|line| line.contains("(NEEDED)"))
                .map(|line| line.split_once('[').unwrap().1.strip_suffix(']').unwrap())
                .collect();
            assert!(names.contains(&needed), "{metadata}");
            assert!(names.iter().all(|name| !name.contains('/')), "{metadata}");
            let file = artifact
                .files
                .iter()
                .find(|file| file.path == path)
                .unwrap();
            assert!(!file.needs_relocation, "{path}");
            let installed = receipt.files.iter().find(|file| file.path == path).unwrap();
            assert_eq!(installed.digest, file.digest);
        }
        assert_eq!(
            command_output(
                Command::new(relocated.join("bin/consumer"))
                    .current_dir(&relocated)
                    .env_remove("LD_LIBRARY_PATH")
                    .env_remove("LD_PRELOAD"),
            ),
            "42\n"
        );
        run(&[
            "install",
            "--verify",
            "--prefix",
            relocated.to_str().unwrap(),
        ]);
        println!("{cc}/{cxx}: verified ELF metadata, I7 capture, relocated consumer, and receipt");
    }
}

#[test]
#[ignore = "requires CMake and a native C compiler"]
fn vcpkg_port_installs_from_an_install_created_lock() {
    use sha2::Sha512;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let write = |relative: &str, text: &[u8]| {
        let file = root.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    for (path, contents) in [
        (
            "demo-1.0.0/CMakeLists.txt",
            "cmake_minimum_required(VERSION 3.16)\nproject(demo C)\nadd_library(demo demo.c)\ninstall(TARGETS demo)\ninstall(FILES demo.h DESTINATION include)\n",
        ),
        ("demo-1.0.0/demo.c", "int demo(void) { return 42; }\n"),
        ("demo-1.0.0/demo.h", "int demo(void);\n"),
        ("demo-1.0.0/LICENSE", "Demo license"),
        ("demo-1.0.0/docs/COPYING", "Third-party license"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, path, contents.as_bytes())
            .unwrap();
    }
    let upstream = archive.into_inner().unwrap().finish().unwrap();
    let sha512 = format!("{:x}", Sha512::digest(&upstream));
    write(
        "ports/versions/d-/demo.json",
        br#"{"versions":[{"version-semver":"1.0.0","path":"$/ports/demo"}]}"#,
    );
    write(
        "ports/ports/demo/vcpkg.json",
        br#"{"name":"demo","version-semver":"1.0.0"}"#,
    );
    write(
        "ports/ports/demo/portfile.cmake",
        format!(
            "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO owner/demo REF v1.0.0 SHA512 {sha512})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\nvcpkg_install_copyright(FILE_LIST \"${{SOURCE_PATH}}/LICENSE\" \"${{SOURCE_PATH}}/docs/COPYING\" COMMENT \"License notices\")\n"
        )
        .as_bytes(),
    );
    // Offline: the upstream archive is already in the pinned-archive cache.
    write(
        &format!("cache/registry/foreign-archives/sha512-{sha512}"),
        &upstream,
    );
    write(
        "dorn.toml",
        format!(
            r#"
[package]
name = "consumer"
version = "1.0.0"
targets = ["{}"]
[registries.ports]
protocol = "vcpkg"
url = "https://ports.example/"
index = "ports"
[dependencies]
"vcpkg/demo" = {{ version = "1", registry = "ports" }}
"#,
            dorn_core::Target::host()
        )
        .as_bytes(),
    );
    let run = |args: &[&str]| {
        command_output(
            Command::new(env!("CARGO_BIN_EXE_dorn"))
                .current_dir(root)
                .args(["--offline", "--cache-dir", "cache"])
                .args(args),
        )
    };
    let prefix = root.join("prefix");
    let installed = run(&["install", "--prefix", prefix.to_str().unwrap()]);
    assert!(
        installed.contains("\ninstalled vcpkg/demo 1.0.0+port.0 -> "),
        "{installed}"
    );
    assert!(prefix.join("include/demo.h").is_file());
    assert_eq!(
        fs::read_to_string(prefix.join("share/demo/copyright")).unwrap(),
        "License notices\n\nLICENSE:\n\nDemo license\n\nCOPYING:\n\nThird-party license\n\n"
    );
    let lock =
        dorn_lockfile::Lockfile::from_str(&fs::read_to_string(root.join("dorn.lock")).unwrap())
            .unwrap();
    let demo = lock
        .packages
        .iter()
        .find(|package| package.name.to_string() == "vcpkg/demo")
        .unwrap();
    assert_eq!(demo.checksum, Some(Digest::of(&upstream)));
    run(&["fetch"]);
    let cas = || dorn_cas::LocalCas::open(root.join("cache/cas")).unwrap();
    cas().verify(&Digest::of(&upstream)).unwrap();

    // The upstream archive is gone, but the binary cache hits, so a locked install needs no source.
    fs::remove_dir_all(root.join("cache/registry/foreign-archives")).unwrap();
    let hex = Digest::of(&upstream).hex();
    let object = root
        .join("cache/cas/objects")
        .join(&hex[..2])
        .join(&hex[2..]);
    fs::remove_file(&object).unwrap();
    let again = root.join("again");
    let reinstalled = run(&["install", "--prefix", again.to_str().unwrap()]);
    assert!(
        reinstalled.contains("installed vcpkg/demo 1.0.0+port.0 -> "),
        "{reinstalled}"
    );
    assert!(again.join("include/demo.h").is_file());
    assert!(!cas().contains(&Digest::of(&upstream)));

    // Upstream replaces the archive in place; a source build must not reuse the old one from CAS.
    fs::write(&object, &upstream).unwrap();
    let replaced = [upstream.as_slice(), b"\0"].concat();
    let new_sha = format!("{:x}", Sha512::digest(&replaced));
    let portfile = root.join("ports/ports/demo/portfile.cmake");
    let text = fs::read_to_string(&portfile)
        .unwrap()
        .replace(&sha512, &new_sha);
    write("ports/ports/demo/portfile.cmake", text.as_bytes());
    write(
        &format!("cache/registry/foreign-archives/sha512-{new_sha}"),
        &replaced,
    );
    let drifted = Command::new(env!("CARGO_BIN_EXE_dorn"))
        .current_dir(root)
        .args([
            "--offline",
            "--cache-dir",
            "cache",
            "build",
            "--profile",
            "debug",
        ])
        .output()
        .unwrap();
    assert!(!drifted.status.success());
    let stderr = String::from_utf8_lossy(&drifted.stderr);
    assert!(stderr.contains("checksum mismatch"), "{stderr}");
}
