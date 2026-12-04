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
        .stdout(predicate::str::contains("--target"));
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
fn lock_exits_with_unimplemented_error() {
    Command::new(assert_cmd::cargo::cargo_bin!("boba"))
        .arg("lock")
        .assert()
        .code(2)
        .stderr("error: lock is not implemented yet\n");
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
