use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

fn boba(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_boba"));
    if cfg!(target_os = "macos") && std::env::var_os("CC").is_none() {
        cmd.env("CC", "/usr/bin/clang");
    }
    cmd.current_dir(dir)
        .args(["--cache-dir", ".boba/cache"])
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "requires GitHub, curl, CMake, and a native C++ compiler"]
fn migrates_upstream_ports_and_builds_a_fmt_consumer() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let vcpkg = "https://raw.githubusercontent.com/microsoft/vcpkg/82a12286b87933ba253617ab98a0494671317cc3/ports";
    let conan = "https://raw.githubusercontent.com/conan-io/conan-center-index/85067200eada12bf8163bdac01f923cdc3c74adf/recipes/fmt/all";
    for (kind, input, url, files, output, fetch) in [
        (
            "vcpkg",
            "fmt",
            format!("{vcpkg}/fmt"),
            ["vcpkg.json", "portfile.cmake"],
            "fmt-output",
            true,
        ),
        (
            "vcpkg",
            "zlib",
            format!("{vcpkg}/zlib"),
            ["vcpkg.json", "portfile.cmake"],
            "zlib-output",
            false,
        ),
        (
            "conan",
            "conan-fmt",
            conan.into(),
            ["conanfile.py", "conandata.yml"],
            "conan-output",
            false,
        ),
    ] {
        let input = dir.join(input);
        fs::create_dir(&input).unwrap();
        for file in files {
            success(
                Command::new("curl")
                    .args(["-fsSL", "--retry", "2", "--max-time", "60"])
                    .arg(format!("{url}/{file}"))
                    .arg("-o")
                    .arg(input.join(file))
                    .output()
                    .unwrap(),
            );
        }
        let mut args = vec!["migrate", kind, input.to_str().unwrap(), "--out", output];
        if fetch {
            args.push("--fetch");
        }
        success(boba(dir, &args));
        let report = fs::read_to_string(dir.join(output).join("MIGRATION.md")).unwrap();
        assert!(report.contains("partial") && report.contains("patch"));
    }
    assert!(
        dir.join("fmt-output/registry/index/fmtlib/fmt.toml")
            .is_file()
    );
    assert!(dir.join("conan-output/index-draft.toml").is_file());
    assert!(dir.join("zlib-output/index-draft.toml").is_file());
    fs::write(
        dir.join("boba.toml"),
        r#"
[package]
name = "consumer"
version = "1.0.0"
[registries.migrated]
url = "./fmt-output/registry"
[dependencies]
"fmtlib/fmt" = { version = "=12.2.1", registry = "migrated" }
"#,
    )
    .unwrap();
    success(boba(dir, &["lock"]));
    let built = success(boba(dir, &["--offline", "build"]));
    assert!(built.contains("built fmtlib/fmt 12.2.1"), "{built}");
    let cached = success(boba(dir, &["--offline", "build"]));
    assert!(cached.contains("cached fmtlib/fmt 12.2.1"), "{cached}");
    let installed = success(boba(dir, &["--offline", "install"]));
    assert!(
        installed.contains("installed fmtlib/fmt 12.2.1"),
        "{installed}"
    );
    fs::write(dir.join("main.cc"), "#include <fmt/format.h>\nint main() { return fmt::format(\"{} + {}\", 2, 3) == \"2 + 3\" ? 0 : 1; }\n").unwrap();
    #[cfg(windows)]
    let consumer = {
        let env = boba_toolchain::ProbeEnv::from_process();
        let toolchain = boba_toolchain::detect(&env)
            .0
            .into_iter()
            .find(|tc| {
                tc.target == boba_core::Target::host()
                    && tc.compiler.family == boba_abi::CompilerFamily::Msvc
            })
            .expect("native MSVC compiler");
        let env = boba_toolchain::msvc_build_env(env, &toolchain).unwrap();
        let consumer = "consumer.exe";
        success(
            Command::new(toolchain.cc)
                .current_dir(dir)
                .env_clear()
                .envs(env.vars)
                .env("PATH", std::env::join_paths(env.path_dirs).unwrap())
                .args([
                    "/nologo",
                    "/std:c++17",
                    "/utf-8",
                    "/EHsc",
                    "/MD",
                    "/I.boba/prefix/include",
                    "main.cc",
                    ".boba/prefix/lib/fmt.lib",
                    "/Fe:consumer.exe",
                ])
                .output()
                .unwrap(),
        );
        consumer
    };
    #[cfg(not(windows))]
    let consumer = {
        success(
            Command::new("c++")
                .current_dir(dir)
                .args([
                    "-std=c++17",
                    "-I.boba/prefix/include",
                    "main.cc",
                    "-L.boba/prefix/lib",
                    "-lfmt",
                    "-o",
                    "consumer",
                ])
                .output()
                .unwrap(),
        );
        "consumer"
    };
    success(Command::new(dir.join(consumer)).output().unwrap());
    println!("{built}{cached}{installed}fmt consumer passed");
}

#[test]
fn cyclonedx_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert!(!boba(dir, &["sbom"]).status.success());
    fs::write(
        dir.join("boba.lock"),
        format!(
            r#"
version = 3
targets = ["x86_64-linux-gnu"]
[[roots]]
source = "path+."
targets = ["x86_64-linux-gnu"]
[[package]]
name = "demo"
version = "1.0.0"
source = "path+."
[[package.dependency]]
name = "vendor/lib"
version = "2.0.0"
source = "registry+boba+https://example.test/"
[[package]]
name = "vendor/lib"
version = "2.0.0"
source = "registry+boba+https://example.test/"
checksum = "blake3:{digest}"
sha256 = "{digest}"
download_url = "https://example.test/lib.tar.gz"
"#,
            digest = "a".repeat(64)
        ),
    )
    .unwrap();
    let args = [
        "--target",
        "x86_64-linux-gnu",
        "sbom",
        "--format",
        "cyclonedx-json",
    ];
    let first = success(boba(dir, &args));
    assert_eq!(
        first,
        include_str!("fixtures/cyclonedx.json").replace("\r\n", "\n")
    );
    let timed: serde_json::Value =
        serde_json::from_str(&success(boba(dir, &[&args[..], &["--timestamp"]].concat()))).unwrap();
    assert!(
        timed["metadata"]["timestamp"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert!(
        !boba(dir, &["--target", "x86_64-windows-msvc", "sbom"])
            .status
            .success()
    );
}

fn publisher(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let project = root.join("project");
    let registry = root.join("registry");
    fs::create_dir_all(project.join("target")).unwrap();
    fs::create_dir(&registry).unwrap();
    fs::write(
        registry.join("config.toml"),
        "index = 1\nprotocol = 'boba'\nurl = 'https://publish.test/'\n",
    )
    .unwrap();
    fs::write(project.join("boba.toml"), "[package]\nname = 'test/lib'\nversion = '1.0.0'\ninclude = ['*.c', 'boba.toml', 'CMakeLists.txt']\nexclude = ['skip.c']\n").unwrap();
    fs::write(project.join("CMakeLists.txt"), "cmake_minimum_required(VERSION 3.15)\nproject(published C)\nadd_library(published STATIC lib.c)\ninstall(TARGETS published ARCHIVE DESTINATION lib)\n").unwrap();
    fs::write(project.join("lib.c"), "int answer(void) { return 42; }\n").unwrap();
    fs::write(project.join("skip.c"), "excluded").unwrap();
    fs::write(project.join("target/ignored.c"), "excluded").unwrap();
    (project, registry)
}

#[test]
fn empty_local_build_exports_an_empty_database() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    #[cfg(unix)]
    let dir = &dir.canonicalize().unwrap();
    let host = boba_core::Target::host();
    let target = if host.os == boba_core::Os::Windows {
        "x86_64-linux-gnu"
    } else {
        "x86_64-windows-msvc"
    };
    fs::write(
        dir.join("boba.toml"),
        format!("[package]\nname = 'empty'\nversion = '1.0.0'\ntargets = ['{host}', '{target}']\n"),
    )
    .unwrap();
    success(boba(dir, &["lock"]));
    success(boba(dir, &["build", "--compile-commands"]));
    assert_eq!(
        fs::read_to_string(dir.join(".boba/compile_commands.json")).unwrap(),
        "[]\n"
    );
    let host_flags_path = dir.join(".boba/compile_flags.txt");
    let host_flags = fs::read_to_string(&host_flags_path).unwrap();
    assert_eq!(
        Path::new(host_flags.lines().last().unwrap()),
        dir.join(".boba/prefix/include")
    );
    success(boba(
        dir,
        &["build", "--target", target, "--compile-commands"],
    ));
    let target_dir = dir.join(".boba/targets").join(target);
    let flags = fs::read_to_string(target_dir.join("compile_flags.txt")).unwrap();
    assert_eq!(
        Path::new(flags.lines().last().unwrap()),
        target_dir.join("prefix/include")
    );
    assert_eq!(fs::read_to_string(host_flags_path).unwrap(), host_flags);
}

#[test]
#[ignore = "requires a native toolchain supported by Boba"]
fn adaptive_lock_prefers_a_cached_compatible_version() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (project, registry) = publisher(root);
    let consumer = root.join("consumer");
    fs::create_dir(&consumer).unwrap();
    let target = boba_core::Target::host().to_string();
    fs::write(
        consumer.join("boba.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
             [dependencies]\n\"test/lib\" = {{ version = '^1.2', registry = 'local' }}\n\
             [registries.local]\nurl = '../registry'\n"
        ),
    )
    .unwrap();
    let publish = |version| {
        fs::write(
            project.join("boba.toml"),
            format!(
                "[package]\nname = 'test/lib'\nversion = '{version}'\n[build]\nbackend = 'recipe'\n"
            ),
        )
        .unwrap();
        fs::write(
            project.join("recipe.toml"),
            format!(
                "recipe = 1\n[package]\nname = 'test/lib'\nversion = '{version}'\n\
             [source]\nurl = 'https://publish.test/source.tar.gz'\nchecksum = '{}'\n\
             [[install]]\nfrom = 'lib.c'\nto = 'include/lib.c'\n",
                boba_core::Digest::of(b"test source")
            ),
        )
        .unwrap();
        success(boba(
            &project,
            &["publish", "--registry", registry.to_str().unwrap()],
        ));
    };
    let lock_path = consumer.join("boba.lock");
    let selected = || {
        boba_lockfile::Lockfile::from_str(&fs::read_to_string(&lock_path).unwrap())
            .unwrap()
            .packages
            .into_iter()
            .find(|pkg| pkg.name.to_string() == "test/lib")
            .unwrap()
            .version
            .to_string()
    };
    publish("1.2.0");
    success(boba(&consumer, &["lock"]));
    assert!(success(boba(&consumer, &["build"])).contains("built test/lib 1.2.0"));
    publish("1.3.0");

    fs::remove_file(&lock_path).unwrap();
    assert!(!boba(&consumer, &["lock", "--locked"]).status.success());
    assert!(!lock_path.exists());
    success(boba(&consumer, &["lock"]));
    assert_eq!(selected(), "1.2.0");
    success(boba(&consumer, &["lock", "--locked"]));

    let (other_target, other_os) = if boba_core::Target::host().os == boba_core::Os::Windows {
        ("x86_64-linux-gnu", "linux")
    } else {
        ("x86_64-windows-msvc", "windows")
    };
    let manifest = consumer.join("boba.toml");
    let input = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        input.replace(
            &format!("targets = ['{target}']"),
            &format!("targets = ['{target}', '{other_target}']"),
        ),
    )
    .unwrap();
    let index = registry.join("index/test/lib.toml");
    let mut contents: toml::Table = fs::read_to_string(&index).unwrap().parse().unwrap();
    let cached_release = contents["version"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|release| release["version"].as_str() == Some("1.2.0"))
        .unwrap()
        .as_table_mut()
        .unwrap();
    let dependency: toml::Table =
        format!("name = 'bad'\nreq = '*'\ncfg = 'cfg(target_os = \"{other_os}\")'\n")
            .parse()
            .unwrap();
    cached_release.insert("dependency".into(), vec![dependency].into());
    fs::write(index, toml::to_string(&contents).unwrap()).unwrap();
    fs::write(
        registry.join("index/bad.toml"),
        format!(
            "[[version]]\nversion = '1.0.0'\nchecksum = '{}'\narchive = 'lib.tar'\n\
             build = {{ backend = 'unsupported-test-backend' }}\n",
            boba_core::Digest::of(b"unused archive")
        ),
    )
    .unwrap();
    fs::remove_file(&lock_path).unwrap();
    let output = boba(&consumer, &["--offline", "-v", "lock"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "cache-aware baseline unavailable; unsupported build backend unsupported-test-backend"
        ),
        "{stderr}"
    );
    success(output);
    let lock: boba_lockfile::Lockfile =
        boba_lockfile::Lockfile::from_str(&fs::read_to_string(lock_path).unwrap()).unwrap();
    let graph = lock.graph_for(&other_target.parse().unwrap()).unwrap();
    assert!(
        graph
            .packages
            .iter()
            .all(|pkg| pkg.name.to_string() != "bad")
    );
    assert!(
        graph.packages.iter().any(|pkg| {
            pkg.name.to_string() == "test/lib" && pkg.version.to_string() == "1.3.0"
        })
    );
}

#[test]
fn relock_does_not_replace_a_buildable_lock_with_a_cycle() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let target = boba_core::Target::host();
    fs::write(
        dir.join("boba.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
             [dependencies]\na = {{ version = '*', registry = 'local' }}\n\
             b = {{ version = '*', registry = 'local' }}\n\
             [registries.local]\nurl = 'registry'\n"
        ),
    )
    .unwrap();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    let release = |version| {
        format!("[[version]]\nversion = '{version}'\nchecksum = '{digest}'\narchive = 'lib.tar'\n")
    };
    for name in ["a", "b"] {
        fs::write(
            registry.join(format!("index/{name}.toml")),
            release("1.0.0"),
        )
        .unwrap();
    }
    success(boba(dir, &["--offline", "lock"]));
    let lock_path = dir.join("boba.lock");
    let baseline = fs::read(&lock_path).unwrap();
    for (name, other) in [("a", "b"), ("b", "a")] {
        fs::write(
            registry.join(format!("index/{name}.toml")),
            format!(
                "{}{}[[version.dependency]]\nname = '{other}'\nreq = '=2'\n",
                release("1.0.0"),
                release("2.0.0")
            ),
        )
        .unwrap();
    }
    let output = success(boba(dir, &["--offline", "lock"]));
    assert!(output.contains("pubgrub fallback"), "{output}");
    assert_eq!(fs::read(lock_path).unwrap(), baseline);
}

#[test]
fn lock_resolves_default_targets_without_a_toolchain() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, registry) = publisher(dir);
    success(boba(
        &project,
        &["publish", "--registry", registry.to_str().unwrap()],
    ));
    fs::write(
        dir.join("boba.toml"),
        "[package]\nname = 'consumer'\nversion = '1.0.0'\n\
         [dependencies]\n\"test/lib\" = { version = '*', registry = 'local' }\n\
         [registries.local]\nurl = 'registry'\n",
    )
    .unwrap();
    for run in 0..2 {
        if run > 0 {
            fs::remove_file(dir.join("boba.lock")).unwrap();
        }
        let output = success(
            Command::new(env!("CARGO_BIN_EXE_boba"))
                .env_clear()
                .current_dir(dir)
                .args(["--cache-dir", ".boba/cache", "--offline", "lock"])
                .output()
                .unwrap(),
        );
        assert!(output.contains("solver: exact ("), "{output}");
        let lock =
            boba_lockfile::Lockfile::from_str(&fs::read_to_string(dir.join("boba.lock")).unwrap())
                .unwrap();
        assert_eq!(lock.targets.len(), 6);
    }
}

#[test]
fn lock_resolves_without_a_target_toolchain() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, registry) = publisher(dir);
    success(boba(
        &project,
        &["publish", "--registry", registry.to_str().unwrap()],
    ));
    fs::write(
        dir.join("boba.toml"),
        "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['aarch64-linux-gnu']\n\
         [dependencies]\n\"test/lib\" = { version = '*', registry = 'local' }\n\
         [registries.local]\nurl = 'registry'\n",
    )
    .unwrap();
    let output = success(
        Command::new(env!("CARGO_BIN_EXE_boba"))
            .env_clear()
            .env("CC", dir.join("missing-compiler"))
            .current_dir(dir)
            .args(["--cache-dir", ".boba/cache", "--offline", "lock"])
            .output()
            .unwrap(),
    );
    assert!(output.contains("solver: exact (auto:"), "{output}");
}

#[test]
fn relock_does_not_replace_a_locked_release_with_an_unsupported_backend() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    fs::write(dir.join("boba.toml"), "[package]\nname = 'consumer'\nversion = '1.0.0'\n[dependencies]\na = { version = '*', registry = 'local' }\n[registries.local]\nurl = 'registry'\n").unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    let release = |version, backend| {
        format!(
            "[[version]]\nversion = '{version}'\nchecksum = '{digest}'\narchive = 'lib.tar'\nbuild = {{ backend = '{backend}' }}\n"
        )
    };
    let index = registry.join("index/a.toml");
    let first = release("1.0.0", "cmake");
    fs::write(&index, &first).unwrap();
    success(boba(dir, &["--offline", "lock"]));
    let lock = dir.join("boba.lock");
    let baseline = fs::read(&lock).unwrap();
    fs::write(
        &index,
        first + &release("2.0.0", "unsupported-test-backend"),
    )
    .unwrap();
    let output = success(boba(dir, &["--offline", "lock"]));
    assert!(output.contains("pubgrub fallback"), "{output}");
    assert_eq!(fs::read(lock).unwrap(), baseline);
}

fn publish_release(root: &Path, name: &str, version: &str) {
    let project = root.join("project");
    let manifest = project.join("boba.toml");
    fs::write(
        &manifest,
        format!("[package]\nname = '{name}'\nversion = '{version}'\n"),
    )
    .unwrap();
    success(boba(&project, &["publish", "--registry", "../registry"]));
}

#[test]
fn relock_preserves_compatible_releases_after_publication() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    publisher(dir);
    fs::write(
        dir.join("boba.toml"),
        "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['x86_64-linux-gnu']\n\
         [dependencies]\na = { version = '^1', registry = 'local' }\n\
         [registries.local]\nurl = 'registry'\n",
    )
    .unwrap();
    publish_release(dir, "a", "1.0.0");
    success(boba(dir, &["--offline", "lock"]));
    let lock = dir.join("boba.lock");
    let previous = fs::read(&lock).unwrap();
    publish_release(dir, "a", "1.1.0");
    success(boba(dir, &["--offline", "lock", "--locked"]));
    assert_eq!(fs::read(&lock).unwrap(), previous);
    success(boba(dir, &["--offline", "lock"]));
    assert_eq!(fs::read(lock).unwrap(), previous);
}

#[test]
fn relock_changes_only_the_selection_invalidated_by_the_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    publisher(dir);
    let manifest = dir.join("boba.toml");
    let input = "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['x86_64-linux-gnu']\n\
                 [dependencies]\na = { version = '^1', registry = 'local' }\n\
                 b = { version = '^1', registry = 'local' }\n\
                 [registries.local]\nurl = 'registry'\n";
    fs::write(&manifest, input).unwrap();
    publish_release(dir, "a", "1.0.0");
    publish_release(dir, "b", "1.0.0");
    success(boba(dir, &["--offline", "lock"]));
    let lock = dir.join("boba.lock");
    let previous = fs::read_to_string(&lock).unwrap();
    publish_release(dir, "a", "2.0.0");
    publish_release(dir, "b", "1.1.0");
    fs::write(
        &manifest,
        input.replace("a = { version = '^1'", "a = { version = '^2'"),
    )
    .unwrap();
    assert!(
        !boba(dir, &["--offline", "lock", "--locked"])
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(&lock).unwrap(), previous);
    success(boba(dir, &["--offline", "lock"]));
    let updated = boba_lockfile::Lockfile::from_str(&fs::read_to_string(lock).unwrap()).unwrap();
    let previous = boba_lockfile::Lockfile::from_str(&previous).unwrap();
    let selected = |name: &str| {
        updated
            .packages
            .iter()
            .find(|p| p.name.to_string() == name)
            .unwrap()
    };
    assert_eq!(selected("a").version.to_string(), "2.0.0");
    assert_eq!(
        selected("b"),
        previous
            .packages
            .iter()
            .find(|p| p.name.to_string() == "b")
            .unwrap()
    );
    success(boba(dir, &["--offline", "lock", "--locked"]));
}

#[test]
fn lock_does_not_increase_build_count_with_an_empty_cache() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let target = boba_core::Target::host();
    fs::write(dir.join("boba.toml"), format!("[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n[dependencies]\na = {{ version = '*', registry = 'local' }}\n[registries.local]\nurl = 'registry'\n")).unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    let release = |version| {
        format!("[[version]]\nversion = '{version}'\nchecksum = '{digest}'\narchive = 'lib.tar'\n")
    };
    let index = registry.join("index/a.toml");
    let first = release("1.0.0");
    fs::write(&index, &first).unwrap();
    fs::write(registry.join("index/b.toml"), release("1.0.0")).unwrap();
    success(boba(dir, &["--offline", "lock"]));
    let lock = dir.join("boba.lock");
    let baseline = fs::read(&lock).unwrap();
    fs::write(
        &index,
        first + &release("2.0.0") + "[[version.dependency]]\nname = 'b'\nreq = '*'\n",
    )
    .unwrap();
    success(boba(dir, &["--offline", "lock"]));
    assert_eq!(fs::read(lock).unwrap(), baseline);
}

#[test]
fn adaptive_lock_rejects_autotools_on_windows_targets() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let digest = boba_core::Digest::of(b"unused offline archive");
    let release = |version| {
        format!("[[version]]\nversion = '{version}'\nchecksum = '{digest}'\narchive = 'lib.tar'\n")
    };
    fs::write(
        registry.join("index/a.toml"),
        release("1.0.0")
            + "build = { backend = 'autotools' }\n"
            + &release("2.0.0")
            + "[[version.dependency]]\nname = 'b'\nreq = '*'\n",
    )
    .unwrap();
    fs::write(registry.join("index/b.toml"), release("1.0.0")).unwrap();
    let lock_path = dir.join("boba.lock");
    for (target, version) in [
        ("x86_64-windows-msvc", "2.0.0"),
        ("x86_64-linux-gnu", "1.0.0"),
    ] {
        fs::write(
            dir.join("boba.toml"),
            format!(
                "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
                 [dependencies]\na = {{ version = '*', registry = 'local' }}\n\
                 [registries.local]\nurl = 'registry'\n"
            ),
        )
        .unwrap();
        let output = success(boba(dir, &["--offline", "lock"]));
        if target == "x86_64-windows-msvc" {
            assert!(
                output.contains("solver: resolvo fallback (unsupported build backend autotools"),
                "{output}"
            );
        } else {
            assert!(output.contains("solver: exact (auto:"), "{output}");
        }
        let lock =
            boba_lockfile::Lockfile::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
        let name = "a".parse().unwrap();
        let package = lock.packages.iter().find(|p| p.name == name).unwrap();
        assert_eq!(package.version.to_string(), version, "{target}: {output}");
        fs::remove_file(&lock_path).unwrap();
    }
}

#[test]
fn lock_accepts_a_pinned_prerelease() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let target = boba_core::Target::host();
    let digest = boba_core::Digest::of(b"offline archive");
    fs::write(
        dir.join("boba.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
             [dependencies]\na = {{ version = '=1.0.0-beta.1', registry = 'local' }}\n\
             [registries.local]\nurl = 'registry'\n"
        ),
    )
    .unwrap();
    fs::write(
        registry.join("index/a.toml"),
        format!(
            "[[version]]\nversion = '1.0.0-beta.1'\nchecksum = '{digest}'\narchive = 'lib.tar'\n"
        ),
    )
    .unwrap();
    let output = success(boba(dir, &["--offline", "lock"]));
    assert!(output.contains("solver: exact (auto:"), "{output}");
    assert!(
        fs::read_to_string(dir.join("boba.lock"))
            .unwrap()
            .contains("1.0.0-beta.1")
    );
}

#[test]
fn lock_ignores_out_of_range_releases() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    for (req, versions) in [
        ("^1", vec!["1.0.0", "2.0.0", "3.0.0"]),
        ("=1", vec!["1.0.0", "2.0.0", "3.0.0"]),
    ] {
        let target = boba_core::Target::host();
        fs::write(
            dir.join("boba.toml"),
            format!(
                "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
                 [dependencies]\na = {{ version = '{req}', registry = 'local' }}\n\
                 [registries.local]\nurl = 'registry'\n"
            ),
        )
        .unwrap();
        let mut index = String::new();
        for version in versions {
            use std::fmt::Write;
            writeln!(
                index,
                "[[version]]\nversion = '{version}'\nchecksum = '{digest}'\narchive = 'lib.tar'"
            )
            .unwrap();
            match version {
                "2.0.0" => index.push_str("[version.features]\nextra = []\n"),
                "3.0.0" => index.push_str("[[version.dependency]]\nname = 'omitted'\nreq = '*'\n"),
                _ => {}
            }
        }
        fs::write(registry.join("index/a.toml"), index).unwrap();
        let output = success(boba(dir, &["--offline", "lock"]));
        assert!(output.contains("solver: exact (auto:"), "{output}");
        fs::remove_file(dir.join("boba.lock")).unwrap();
    }
}

#[test]
fn offline_lock_is_deterministic_and_fallback_is_explicit() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let target = boba_core::Target::host();
    let manifest =
        format!("[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n");
    fs::write(dir.join("boba.toml"), &manifest).unwrap();
    success(boba(dir, &["--offline", "lock"]));
    let (_, registry) = publisher(dir);
    fs::create_dir_all(registry.join("index/test")).unwrap();
    let digest = boba_core::Digest::of(b"unused offline archive");
    fs::write(
        registry.join("index/test/lib.toml"),
        format!(
            "[[version]]\nversion = '1.0.0'\nchecksum = '{digest}'\narchive = 'lib.tar'\n\
             [[version]]\nversion = '1.1.0'\nchecksum = '{digest}'\narchive = 'lib.tar'\n"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("boba.toml"),
        format!(
            "{manifest}[dependencies]\n\"test/lib\" = {{ version = '^1', registry = 'local' }}\n\
         [registries.local]\nurl = 'registry'\n"
        ),
    )
    .unwrap();
    let path = dir.join("boba.lock");
    fs::remove_file(&path).unwrap();
    success(boba(dir, &["--offline", "lock"]));
    let default = fs::read(&path).unwrap();
    for _ in 0..2 {
        fs::remove_file(&path).unwrap();
        let result = boba(dir, &["--offline", "-v", "lock"]);
        assert!(String::from_utf8_lossy(&result.stderr).contains("estimated exact"));
        let output = success(result);
        assert!(output.contains("solver: exact ("), "{output}");
        assert_eq!(fs::read(&path).unwrap(), default);
    }
    success(boba(dir, &["--offline", "lock", "--locked"]));
    assert_eq!(fs::read(&path).unwrap(), default);
    let index = registry.join("index/test/lib.toml");
    let mut data = fs::read_to_string(&index).unwrap();
    data.push_str("[version.features]\nf = []\n");
    fs::write(index, data).unwrap();
    let path = dir.join("boba.toml");
    let data = fs::read_to_string(&path).unwrap().replace(
        "version = '^1', registry",
        "version = '^1', features = ['f'], registry",
    );
    fs::write(path, data).unwrap();
    let output = success(boba(dir, &["--offline", "lock"]));
    assert!(output.contains("solver: pubgrub fallback"), "{output}");
    assert!(
        output.contains("preserving prior lock selections"),
        "{output}"
    );
    let lock =
        boba_lockfile::Lockfile::from_str(&fs::read_to_string(dir.join("boba.lock")).unwrap())
            .unwrap();
    assert!(lock.packages.iter().any(|p| p.features.contains_key("f")));
}

#[test]
fn fast_fallback_rejects_a_seed_with_an_unsupported_backend() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let target = boba_core::Target::host();
    fs::write(dir.join("boba.toml"), format!("[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n[dependencies]\na = {{ version = '*', registry = 'local' }}\n[registries.local]\nurl = 'registry'\n")).unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    fs::write(
        registry.join("index/a.toml"),
        format!("[[version]]\nversion = '1.0.0'\nchecksum = '{digest}'\narchive = 'a.tar'\nbuild = {{ backend = 'unsupported-test-backend' }}\n"),
    )
    .unwrap();
    let output = success(boba(dir, &["--offline", "lock"]));
    assert!(output.contains("solver: pubgrub fallback"), "{output}");
}

#[test]
fn lock_rejects_msbuild_candidates_on_unsupported_platforms() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir(registry.join("index")).unwrap();
    let digest = boba_core::Digest::of(b"offline archive");
    fs::write(
        registry.join("index/a.toml"),
        format!("[[version]]\nversion = '1.0.0'\nchecksum = '{digest}'\narchive = 'a.tar'\nbuild = {{ backend = 'msbuild' }}\n"),
    )
    .unwrap();
    let mut targets = vec!["x86_64-linux-gnu", "aarch64-apple-darwin"];
    if !cfg!(windows) {
        targets.push("x86_64-windows-msvc");
    }
    for target in targets {
        fs::write(
            dir.join("boba.toml"),
            format!("[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n[dependencies]\na = {{ version = '*', registry = 'local' }}\n[registries.local]\nurl = 'registry'\n"),
        )
        .unwrap();
        let output = success(boba(dir, &["--offline", "lock"]));
        assert!(
            output.contains("fallback (unsupported build backend msbuild"),
            "{target}: {output}"
        );
        fs::remove_file(dir.join("boba.lock")).unwrap();
    }
}

#[test]
fn lock_help_does_not_expose_solver_controls() {
    let temp = tempfile::tempdir().unwrap();
    let help = success(boba(temp.path(), &["lock", "--help"]));
    assert!(help.contains("--locked"));
    for flag in ["--solver", "--solve-budget", "--prefer-cached"] {
        assert!(!help.contains(flag));
        assert!(!boba(temp.path(), &["lock", flag]).status.success());
    }
}

#[test]
fn offline_adaptive_lock_reports_deterministic_solver_decisions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, registry) = publisher(dir);
    fs::create_dir_all(registry.join("index/test")).unwrap();
    let digest = boba_core::Digest::of(b"unused offline archive");
    let target = boba_core::Target::host();
    fs::write(
        dir.join("boba.toml"),
        format!(
            "[package]\nname = 'consumer'\nversion = '1.0.0'\ntargets = ['{target}']\n\
         [dependencies]\n\"test/lib0\" = {{ version = '*', registry = 'local' }}\n\
         [registries.local]\nurl = 'registry'\n"
        ),
    )
    .unwrap();
    for package in 0..8 {
        let mut index = String::new();
        for version in 0..4 {
            use std::fmt::Write;
            writeln!(
                index,
                "[[version]]\nversion = '1.{version}.0'\nchecksum = '{digest}'\narchive = 'lib.tar'"
            )
            .unwrap();
            if package == 0 {
                for child in 1..8 {
                    writeln!(
                        index,
                        "[[version.dependency]]\nname = 'test/lib{child}'\nreq = '*'"
                    )
                    .unwrap();
                }
            }
        }
        fs::write(
            registry.join(format!("index/test/lib{package}.toml")),
            index,
        )
        .unwrap();
    }
    let path = dir.join("boba.lock");
    let auto = || {
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        let output = success(boba(dir, &["--offline", "lock"]));
        let decision = output
            .lines()
            .find(|line| {
                (line.starts_with("solver: exact (auto: ")
                    || line.starts_with("solver: hybrid (auto: "))
                    && line.ends_with(')')
            })
            .unwrap_or_else(|| panic!("{output}"));
        (decision.to_owned(), fs::read(&path).unwrap())
    };
    let first = auto();
    let second = auto();
    assert_eq!(first.0, second.0);
    assert!(first.1 == second.1, "auto wrote different lock bytes");
}

#[test]
fn deterministic_signed_publish_refuses_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let (project, registry) = publisher(temp.path());
    let key = temp.path().join("seed");
    fs::write(&key, [42; 32]).unwrap();
    let args = [
        "publish",
        "--registry",
        registry.to_str().unwrap(),
        "--signing-key",
        key.to_str().unwrap(),
    ];
    success(boba(&project, &args));
    let index = registry.join("index/test/lib.toml");
    let original = fs::read(&index).unwrap();
    let sig = fs::read(index.with_extension("toml.sig")).unwrap();
    let pins = boba_registry::signing::keys(&[
        "ed25519:GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE=".into(),
    ])
    .unwrap();
    boba_registry::signing::verify(&pins, "index/test/lib.toml", &original, Some(&sig)).unwrap();
    let failed = boba(&project, &args);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("duplicate version"));
    assert_eq!(fs::read(&index).unwrap(), original);
    let archive = || {
        fs::read_dir(registry.join("archives"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    };
    let original_archive = fs::read(archive()).unwrap();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(original_archive.as_slice()));
    let files = tar
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            assert_eq!(entry.header().mtime().unwrap(), 0);
            assert_eq!(entry.header().uid().unwrap(), 0);
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            entry.path().unwrap().to_string_lossy().into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(files, ["CMakeLists.txt", "boba.toml", "lib.c"]);
    fs::remove_file(&index).unwrap();
    success(boba(&project, &args));
    assert_eq!(fs::read(archive()).unwrap(), original_archive);
    assert_eq!(fs::read(&index).unwrap(), original);
}

#[test]
#[ignore = "requires CMake and a native C compiler"]
fn publish_lock_build_and_export_compile_commands() {
    let temp = tempfile::tempdir().unwrap();
    let (project, registry) = publisher(temp.path());
    print!(
        "{}",
        success(boba(
            &project,
            &["publish", "--registry", registry.to_str().unwrap()],
        ))
    );
    let consumer = temp.path().join("consumer");
    fs::create_dir(&consumer).unwrap();
    let file_url = url::Url::from_directory_path(&registry).unwrap();
    fs::write(consumer.join("boba.toml"), format!("[package]\nname = 'consumer'\nversion = '1.0.0'\n[dependencies]\n\"test/lib\" = {{ version = '1', registry = 'test' }}\n[registries.test]\nurl = '{file_url}'\n")).unwrap();
    success(boba(&consumer, &["lock"]));
    let sbom: serde_json::Value =
        serde_json::from_str(&success(boba(&consumer, &["sbom"]))).unwrap();
    assert_eq!(sbom["components"][1]["hashes"][1]["alg"], "SHA-256");
    let output = success(boba(&consumer, &["build", "--compile-commands"]));
    print!("{output}");
    assert!(output.starts_with("built test/lib 1.0.0 "));
    let path = consumer.join(".boba/compile_commands.json");
    let data = fs::read(&path).unwrap();
    let commands: Vec<serde_json::Value> = serde_json::from_slice(&data).unwrap();
    assert_eq!(commands.len(), 1);
    assert!(commands[0]["file"].as_str().unwrap().ends_with("lib.c"));
    assert!(
        fs::read_to_string(consumer.join(".boba/compile_flags.txt"))
            .unwrap()
            .contains("prefix")
    );
    assert!(success(boba(&consumer, &["build", "--compile-commands"])).starts_with("cached "));
    assert_eq!(fs::read(path).unwrap(), data);
}
