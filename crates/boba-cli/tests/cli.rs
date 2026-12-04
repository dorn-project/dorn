use assert_cmd::Command;
use boba_core::Target;
use predicates::prelude::*;

#[test]
fn help_lists_commands_and_global_flags() {
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage: boba"))
        .stdout(predicate::str::contains("toolchain"))
        .stdout(predicate::str::contains("--manifest-path"))
        .stdout(predicate::str::contains("--offline"))
        .stdout(predicate::str::contains("--cache-dir"))
        .stdout(predicate::str::contains("--target"));
}

#[test]
fn toolchain_list_accepts_global_cache_dir_and_hides_unimplemented_probes() {
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .args(["toolchain", "list", "--cache-dir", "custom cache"])
        .env("PATH", "")
        .env_remove("CC")
        .env_remove("CXX")
        .assert()
        .success()
        .stderr(predicate::str::contains("unimplemented").not());
}

#[test]
fn init_writes_a_valid_manifest_and_does_not_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("Example Project");
    let manifest_path = dir.join("boba.toml");
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .arg("init")
        .arg(&dir)
        .assert()
        .success();
    let manifest = boba_manifest::Manifest::from_path(&manifest_path).unwrap();
    assert_eq!(manifest.package.name.to_string(), "example-project");
    let original = std::fs::read(&manifest_path).unwrap();

    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .arg("init")
        .current_dir(&dir)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("manifest already exists"));
    assert_eq!(std::fs::read(manifest_path).unwrap(), original);
}

#[test]
fn fetch_and_build_require_a_lock() {
    let temp = tempfile::tempdir().unwrap();
    for operation in ["fetch", "build"] {
        Command::new(assert_cmd::cargo::cargo_bin!("boba"))
            .current_dir(temp.path())
            .args([operation, "--cache-dir", "cache"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("run boba lock"));
    }
}

#[test]
fn install_verification_and_uninstall_do_not_require_a_lock() {
    let temp = tempfile::tempdir().unwrap();
    let command = |args: &[&str]| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("boba"));
        command
            .current_dir(temp.path())
            .args(["--cache-dir", "cache"])
            .args(args);
        command
    };
    command(&["install", "--verify"]).assert().success();
    command(&["uninstall", "madler/zlib"]).assert().success();
    command(&["install"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("run boba lock"));
    command(&["install", "--prefix", "relative"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid install path"));
}

#[test]
fn lock_resolves_a_local_index_and_locked_never_changes_the_file() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir_all(path.join("registry/index/madler")).unwrap();
    fs::write(
        path.join("registry/config.toml"),
        "index = 1\nprotocol = 'boba'\nurl = 'https://fixtures.example/'",
    )
    .unwrap();
    let digest = boba_core::Digest::of(b"fixture archive");
    fs::write(
        path.join("registry/index/madler/zlib.toml"),
        format!(
            r#"
[[version]]
version = "1.3.1"
checksum = "{digest}"
archive = "zlib.tar"
"#
        ),
    )
    .unwrap();
    const MANIFEST: &str = r#"
[package]
name = "consumer"
version = "1.0.0"
targets = ["x86_64-linux-gnu", "x86_64-windows-msvc"]
[registries.fixture]
protocol = "boba"
url = "https://fixtures.example/"
index = "registry"
[target.'cfg(windows)'.dependencies]
"madler/zlib" = { version = "1.3", registry = "fixture" }
"#;
    let manifest = path.join("project.toml");
    fs::write(&manifest, MANIFEST).unwrap();
    let run = || {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("boba"));
        command.arg("lock").arg("--manifest-path").arg(&manifest);
        command
    };
    let lock_path = path.join("boba.lock");
    run()
        .arg("--locked")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("would change"));
    assert!(!lock_path.exists());
    run().assert().success();
    let original = fs::read_to_string(&lock_path).unwrap();
    let lock = boba_lockfile::Lockfile::from_str(&original).unwrap();
    let linux = lock
        .graph_for(&"x86_64-linux-gnu".parse().unwrap())
        .unwrap();
    let windows = lock
        .graph_for(&"x86_64-windows-msvc".parse().unwrap())
        .unwrap();
    assert_eq!(linux.packages.len(), 1);
    assert_eq!(windows.packages.len(), 2);
    assert_eq!(windows.packages[1].checksum, Some(digest));
    let cache = path.join("cache");
    let cas = boba_cas::LocalCas::open(cache.join("cas")).unwrap();
    let fetch = |target: &str| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("boba"));
        command
            .args(["fetch", "--target", target, "--manifest-path"])
            .arg(&manifest)
            .arg("--cache-dir")
            .arg(&cache);
        command
    };
    fetch("x86_64-linux-gnu").assert().success();
    assert!(!cas.contains(&digest));
    fs::write(path.join("registry/zlib.tar"), b"wrong archive").unwrap();
    fetch("x86_64-windows-msvc")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
    assert!(!cas.contains(&digest));
    fs::write(path.join("registry/zlib.tar"), b"fixture archive").unwrap();
    fetch("x86_64-windows-msvc").assert().success();
    cas.verify(&digest).unwrap();
    run().arg("--locked").assert().success();
    let file_url = url::Url::from_directory_path(path.join("registry")).unwrap();
    fs::write(
        &manifest,
        MANIFEST.replace(
            "protocol = \"boba\"\nurl = \"https://fixtures.example/\"\nindex = \"registry\"",
            &format!("url = \"{file_url}\""),
        ),
    )
    .unwrap();
    run().args(["--offline", "--locked"]).assert().success();
    fs::write(&manifest, MANIFEST.replace("1.0.0", "1.1.0")).unwrap();
    run()
        .arg("--locked")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("would change"));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), original);
    run().assert().success();
    assert_ne!(fs::read_to_string(&lock_path).unwrap(), original);
}

#[test]
fn invalid_target_is_a_usage_error() {
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .args(["abi", "show", "--target", "invalid"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid target triple"));
}

#[test]
fn abi_show_reports_host_even_with_a_target_override() {
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .args(["abi", "show", "--target", "aarch64-macos", "-vv"])
        .assert()
        .success()
        .stdout(format!("{}\n", Target::host()));
}

#[test]
fn architecture_file_examples_parse() {
    let architecture = include_str!("../../../ARCHITECTURE.md");
    let example = |name| {
        let (_, section) = architecture.split_once(name).unwrap();
        let (_, toml) = section.split_once("```toml").unwrap();
        toml.split_once("```").unwrap().0.trim()
    };
    let manifest = boba_manifest::Manifest::from_str(example("### Example `boba.toml`")).unwrap();
    let lock = boba_lockfile::Lockfile::from_str(example("### Example `boba.lock`")).unwrap();
    assert_eq!(manifest.package.name, lock.packages[0].name);
    assert_eq!(manifest.package.targets, lock.targets);
    for (spec, edge) in manifest
        .dependencies()
        .iter()
        .zip(&lock.packages[0].dependencies)
    {
        assert_eq!(spec.name, edge.name);
        assert_eq!(spec.source, edge.source);
        assert_eq!(spec.cfg, edge.cfg);
        assert!(spec.req.matches(&edge.version));
    }
    assert_eq!(lock.packages[0].dependencies.len(), 2);
    let windows = "x86_64-windows-msvc".parse().unwrap();
    let linux = "x86_64-linux-gnu".parse().unwrap();
    assert_eq!(lock.graph_for(&windows).unwrap().packages.len(), 3);
    assert_eq!(lock.graph_for(&linux).unwrap().packages.len(), 2);
    assert_eq!(
        boba_lockfile::Lockfile::from_str(&lock.to_string().unwrap()).unwrap(),
        lock
    );
}
