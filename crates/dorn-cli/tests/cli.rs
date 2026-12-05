use assert_cmd::Command;
use dorn_core::Target;
use predicates::prelude::*;

#[test]
fn help_lists_commands_and_global_flags() {
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage: dorn"))
        .stdout(predicate::str::contains("toolchain"))
        .stdout(predicate::str::contains("--manifest-path"))
        .stdout(predicate::str::contains("--offline"))
        .stdout(predicate::str::contains("--cache-dir"))
        .stdout(predicate::str::contains("--target"));
}

#[test]
fn toolchain_list_accepts_global_cache_dir_and_hides_unimplemented_probes() {
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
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
    let manifest_path = dir.join("dorn.toml");
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .arg("init")
        .arg(&dir)
        .assert()
        .success();
    let manifest = dorn_manifest::Manifest::from_path(&manifest_path).unwrap();
    assert_eq!(manifest.package.name.to_string(), "example-project");
    let original = std::fs::read(&manifest_path).unwrap();

    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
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
        Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
            .current_dir(temp.path())
            .args([operation, "--cache-dir", "cache"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("run dorn lock"));
    }
}

#[test]
fn install_verification_and_uninstall_do_not_require_a_lock() {
    let temp = tempfile::tempdir().unwrap();
    let command = |args: &[&str]| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        command
            .current_dir(temp.path())
            .args(["--cache-dir", "cache"])
            .args(args);
        command
    };
    command(&["install", "--verify"]).assert().success();
    command(&["uninstall", "madler/zlib"]).assert().success();
    let lock = temp.path().join("dorn.lock");
    assert!(!lock.exists());
    command(&["install"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("could not read \"dorn.toml\""));
    command(&["install", "--prefix", "relative"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid install path"));
    assert!(!lock.exists());
}

#[test]
fn install_does_not_replace_an_invalid_lock() {
    let temp = tempfile::tempdir().unwrap();
    let lock = temp.path().join("dorn.lock");
    std::fs::write(&lock, "invalid lock").unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .current_dir(temp.path())
        .args(["--cache-dir", "cache", "install"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid lock"));
    assert_eq!(std::fs::read_to_string(lock).unwrap(), "invalid lock");
}

#[test]
fn offline_example_locks_and_rechecks_without_network() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("registry/index")).unwrap();
    for (name, contents) in [
        (
            "dorn.toml",
            include_str!("../../../examples/offline/dorn.toml"),
        ),
        (
            "registry/config.toml",
            include_str!("../../../examples/offline/registry/config.toml"),
        ),
        (
            "registry/index/hello.toml",
            include_str!("../../../examples/offline/registry/index/hello.toml"),
        ),
    ] {
        fs::write(root.join(name), contents).unwrap();
    }

    let lock = || {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        cmd.current_dir(root)
            .args(["lock", "--offline", "--cache-dir", "cache"]);
        cmd
    };
    let path = root.join("dorn.lock");
    lock()
        .arg("--locked")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("would change"));
    assert!(!path.exists());
    lock().assert().success();
    let first = fs::read_to_string(&path).unwrap();
    assert!(first.contains("name = \"hello\""));
    lock().arg("--locked").assert().success();
    assert_eq!(fs::read_to_string(path).unwrap(), first);

    for target in Target::TIER1 {
        Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
            .current_dir(root)
            .args(["sbom", "--offline", "--target", &target.to_string()])
            .assert()
            .success()
            .stdout(predicate::str::contains("\"name\": \"hello\""));
    }
}

#[test]
fn lock_resolves_a_local_index_and_locked_never_changes_the_file() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir_all(path.join("registry/index/madler")).unwrap();
    fs::write(
        path.join("registry/config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://fixtures.example/'",
    )
    .unwrap();
    let digest = dorn_core::Digest::of(b"fixture archive");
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
protocol = "dorn"
url = "https://fixtures.example/"
index = "registry"
[target.'cfg(windows)'.dependencies]
"madler/zlib" = { version = "1.3", registry = "fixture" }
"#;
    let manifest = path.join("project.toml");
    fs::write(&manifest, MANIFEST).unwrap();
    let run = || {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        command.arg("lock").arg("--manifest-path").arg(&manifest);
        command
    };
    let lock_path = path.join("dorn.lock");
    run()
        .arg("--locked")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("would change"));
    assert!(!lock_path.exists());
    run().assert().success();
    let original = fs::read_to_string(&lock_path).unwrap();
    let lock = dorn_lockfile::Lockfile::from_str(&original).unwrap();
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
    let cas = dorn_cas::LocalCas::open(cache.join("cas")).unwrap();
    let fetch = |target: &str| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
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
    let rooted = fs::read_dir(cache.join("roots"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let key = dorn_core::Digest::of(
        manifest
            .canonicalize()
            .unwrap()
            .as_os_str()
            .as_encoded_bytes(),
    );
    let name = if cfg!(windows) {
        format!("{}.toml", key.hex())
    } else {
        format!("{key}.toml")
    };
    assert_eq!(rooted.file_name().unwrap(), name.as_str());
    assert!(
        fs::read_to_string(rooted)
            .unwrap()
            .contains(&digest.to_string())
    );
    run().arg("--locked").assert().success();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |mode| {
            for dir in [cache.join("cas"), cache.join("roots"), cache.clone()] {
                fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
            }
        };
        mode(0o555);
        let read_only = run()
            .arg("--locked")
            .arg("--cache-dir")
            .arg(&cache)
            .output();
        mode(0o755);
        let read_only = read_only.unwrap();
        assert!(
            read_only.status.success(),
            "{}",
            String::from_utf8_lossy(&read_only.stderr)
        );
    }
    let file_url = url::Url::from_directory_path(path.join("registry")).unwrap();
    fs::write(
        &manifest,
        MANIFEST.replace(
            "protocol = \"dorn\"\nurl = \"https://fixtures.example/\"\nindex = \"registry\"",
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
fn manifest_pins_make_an_unsigned_local_index_an_error() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir_all(path.join("registry/index")).unwrap();
    let key = "ed25519:11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";
    fs::write(
        path.join("registry/config.toml"),
        format!(
            "index = 1\nprotocol = 'dorn'\nurl = 'https://fixtures.example/'\nkeys = ['{key}']\n"
        ),
    )
    .unwrap();
    fs::write(
        path.join("registry/index/lib.toml"),
        format!(
            r#"
[[version]]
version = "1.0.0"
checksum = "{}"
archive = "source.tar.gz"
"#,
            dorn_core::Digest::of(b"archive")
        ),
    )
    .unwrap();
    let unpinned = r#"
[package]
name = "consumer"
version = "1.0.0"
[dependencies]
lib = { version = "1", registry = "fixture" }
[registries.fixture]
url = "registry"
"#;
    let manifest = path.join("dorn.toml");
    fs::write(&manifest, unpinned).unwrap();
    let run = || {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        cmd.current_dir(path).args(["--cache-dir", "cache", "lock"]);
        cmd
    };
    run().assert().success();
    fs::write(manifest, format!("{unpinned}trusted-keys = ['{key}']\n")).unwrap();
    run().assert().failure().stderr(predicate::str::contains(
        "missing or invalid signature for index/lib.toml",
    ));
}

#[test]
fn workspace_members_share_one_lock_and_union_features() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    for name in ["a", "b", "registry/index"] {
        fs::create_dir_all(path.join(name)).unwrap();
    }
    let registry = path.join("registry");
    let digest = dorn_core::Digest::of(b"archive bytes");
    fs::write(registry.join("source.tar.gz"), b"archive bytes").unwrap();
    fs::write(
        registry.join("config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://fixtures.example/'",
    )
    .unwrap();
    fs::write(
        registry.join("index/lib.toml"),
        format!(
            r#"
[[version]]
version = "1.0.0"
checksum = "{digest}"
archive = "source.tar.gz"
features = {{ alpha = [], beta = [] }}
"#
        ),
    )
    .unwrap();
    let registry_url = url::Url::from_directory_path(&registry).unwrap();
    for (name, feature, targets) in [
        ("a", "alpha", r#"["x86_64-linux-gnu"]"#),
        ("b", "beta", r#"["x86_64-linux-gnu", "aarch64-macos"]"#),
    ] {
        fs::write(
            path.join(name).join("dorn.toml"),
            format!(
                r#"
[package]
name = "{name}"
version = "1.0.0"
targets = {targets}
[registries.fixture]
url = "{registry_url}"
[dependencies]
lib = {{ version = "1", features = ["{feature}"], registry = "fixture" }}
"#,
            ),
        )
        .unwrap();
    }
    let manifest = path.join("dorn.toml");
    let write_members = |members: &str| {
        fs::write(&manifest, format!("[workspace]\nmembers = {members}\n")).unwrap()
    };
    let run = |command: &str| {
        let mut cmd = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        cmd.current_dir(path)
            .args(["--cache-dir", "cache", command]);
        cmd
    };
    write_members(r#"["a", "b"]"#);
    let lock_path = path.join("dorn.lock");
    fs::write(&lock_path, "version = 2\n").unwrap();
    run("lock").arg("--locked").assert().failure();
    run("lock")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unsupported lockfile version 2"));
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), "version = 2\n");
    fs::remove_file(&lock_path).unwrap();
    run("lock").assert().success();
    let lock = dorn_lockfile::Lockfile::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(
        lock.roots
            .iter()
            .map(|root| root.source.to_string())
            .collect::<Vec<_>>(),
        ["path+a", "path+b"]
    );
    let linux = "x86_64-linux-gnu".parse().unwrap();
    let mac = "aarch64-macos".parse().unwrap();
    assert_eq!(lock.graph_for(&linux).unwrap().packages.len(), 3);
    assert_eq!(lock.graph_for(&mac).unwrap().packages.len(), 2);
    let features = &lock
        .packages
        .iter()
        .find(|package| package.name.leaf() == "lib")
        .unwrap()
        .features;
    assert_eq!(features["alpha"], [linux]);
    assert_eq!(features["beta"].len(), 2);
    run("fetch")
        .args(["--target", "x86_64-linux-gnu"])
        .assert()
        .success();
    assert!(
        dorn_cas::LocalCas::open(path.join("cache/cas"))
            .unwrap()
            .contains(&digest)
    );
    assert!(!path.join("a/dorn.lock").exists());
    assert!(!path.join("b/dorn.lock").exists());
    write_members(r#"["b", "a"]"#);
    run("lock").arg("--locked").assert().success();
    run("lock")
        .args(["--manifest-path", "a/dorn.toml", "--locked"])
        .assert()
        .success();
    assert!(!path.join("a/dorn.lock").exists());
    for invalid in [r#"[]"#, r#"["a", "a"]"#, r#"["../outside"]"#] {
        write_members(invalid);
        run("lock").assert().failure();
    }
}

#[cfg(unix)]
#[test]
fn cache_gc_keeps_roots_artifacts_and_fresh_objects() {
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cas = dorn_cas::LocalCas::open(root.join("cas")).unwrap();
    let run = |args: &[&str]| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        command.arg("--cache-dir").arg(root).arg("cache").args(args);
        command
    };
    run(&["verify"])
        .assert()
        .success()
        .stdout("verified 0 CAS objects\n");
    let old = |bytes: &[u8]| {
        let digest = cas.put_bytes(bytes).unwrap();
        fs::File::open(cas.path(&digest))
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(7200)),
            )
            .unwrap();
        digest
    };
    let archive = old(b"source archive");
    let file = old(b"installed file");
    let garbage = old(b"garbage");
    let fresh = cas.put_bytes(b"fresh").unwrap();
    fs::create_dir(root.join("roots")).unwrap();
    fs::write(
        root.join("roots/project.toml"),
        format!("digests = ['{archive}']\n"),
    )
    .unwrap();
    let index = root.join("binary-cache/index-v1/ab");
    fs::create_dir_all(&index).unwrap();
    let artifact = old(format!("schema = 1\nnon_hermetic = false\n[[files]]\npath = 'lib/demo.a'\ndigest = '{file}'\nexecutable = false\nneeds_relocation = false\n").as_bytes());
    fs::write(index.join("a".repeat(62)), artifact.to_string()).unwrap();
    let legacy = root.join("binary-cache/index/ab");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("a".repeat(62)), garbage.to_string()).unwrap();
    run(&["gc", "--dry-run"])
        .assert()
        .success()
        .stdout("would free 7 bytes (1 CAS objects)\n");
    assert!(cas.contains(&garbage));
    run(&["gc"])
        .assert()
        .success()
        .stdout("freed 7 bytes (1 CAS objects)\n");
    assert!(!cas.contains(&garbage));
    run(&["verify"])
        .assert()
        .success()
        .stdout("verified 4 CAS objects\n");
    for digest in [archive, file, artifact, fresh] {
        assert!(cas.contains(&digest));
    }
    fs::write(root.join("roots/project.toml"), "digests = ['invalid']").unwrap();
    run(&["gc"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("read cache roots"));
    assert!(cas.contains(&archive));
    let corrupt = dorn_core::Digest::of(b"missing bytes");
    let path = cas.path(&corrupt);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"wrong bytes").unwrap();
    run(&["verify"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("contains bytes with digest"));
}

#[test]
fn invalid_target_is_a_usage_error() {
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .args(["abi", "show", "--target", "invalid"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid target triple"));
}

#[test]
fn abi_show_reports_host_even_with_a_target_override() {
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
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
    let manifest = dorn_manifest::Manifest::from_str(example("### Example `dorn.toml`")).unwrap();
    let lock = dorn_lockfile::Lockfile::from_str(example("### Example `dorn.lock`")).unwrap();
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
        dorn_lockfile::Lockfile::from_str(&lock.to_string().unwrap()).unwrap(),
        lock
    );
}

#[test]
fn vcpkg_registry_with_reviewed_overlay_locks_and_fetches_offline() {
    use sha2::{Digest as _, Sha512};
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let write = |relative: &str, text: &[u8]| {
        let file = path.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let upstream = b"demo 1.0.0 upstream archive";
    let sha512 = format!("{:x}", Sha512::digest(upstream));
    let versions = |port_version: u32| {
        format!(
            r#"{{"versions":[{{"version-semver":"1.0.0","port-version":{port_version},"path":"$/ports/demo"}}]}}"#
        )
    };
    write("ports/versions/d-/demo.json", versions(1).as_bytes());
    write(
        "ports/ports/demo/vcpkg.json",
        br#"{"name":"demo","version-semver":"1.0.0","port-version":1}"#,
    );
    write(
        "ports/ports/demo/portfile.cmake",
        format!(
            "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO owner/demo REF v1.0.0 SHA512 {sha512})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\n"
        )
        .as_bytes(),
    );
    write(
        "ports/versions/t-/tool.json",
        br#"{"versions":[{"version-semver":"2.0.0","path":"$/ports/tool"}]}"#,
    );
    write(
        "ports/ports/tool/vcpkg.json",
        br#"{"name":"tool","version-semver":"2.0.0"}"#,
    );
    write(
        "ports/ports/tool/portfile.cmake",
        b"execute_process(COMMAND make)\n",
    );
    // app 2.0.0 needs a port with no usable release, so the solver must fall back to 1.0.0.
    write(
        "ports/versions/a-/app.json",
        br#"{"versions":[{"version-semver":"2.0.0","path":"$/ports/app/2"},{"version-semver":"1.0.0","path":"$/ports/app/1"}]}"#,
    );
    write(
        "ports/ports/app/2/vcpkg.json",
        br#"{"name":"app","version-semver":"2.0.0","dependencies":["broken"]}"#,
    );
    write(
        "ports/ports/app/1/vcpkg.json",
        br#"{"name":"app","version-semver":"1.0.0"}"#,
    );
    let portfile = format!(
        "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO owner/app REF v1 SHA512 {sha512})\nvcpkg_cmake_configure(SOURCE_PATH \"${{SOURCE_PATH}}\")\nvcpkg_cmake_install()\n"
    );
    write("ports/ports/app/2/portfile.cmake", portfile.as_bytes());
    write("ports/ports/app/1/portfile.cmake", portfile.as_bytes());
    write(
        "ports/versions/b-/broken.json",
        br#"{"versions":[{"version-semver":"1.0.0","path":"$/ports/broken"}]}"#,
    );
    write(
        "ports/ports/broken/vcpkg.json",
        br#"{"name":"broken","version-semver":"1.0.0"}"#,
    );
    write(
        "ports/ports/broken/portfile.cmake",
        b"execute_process(COMMAND make)\n",
    );
    let reviewed = b"reviewed tool 2.0.0 archive";
    write(
        "reviewed/config.toml",
        b"index = 1\nprotocol = 'dorn'\nurl = 'https://reviewed.example/'\n",
    );
    write(
        "reviewed/index/vcpkg/tool.toml",
        format!(
            "[[version]]\nversion = '2.0.0'\nchecksum = '{}'\narchive = 'tool.tar.gz'\n",
            dorn_core::Digest::of(reviewed)
        )
        .as_bytes(),
    );
    write("reviewed/tool.tar.gz", reviewed);
    // Offline: the upstream archive is already in the pinned-archive cache.
    write(
        &format!("cache/registry/foreign-archives/sha512-{sha512}"),
        upstream,
    );
    write(
        "dorn.toml",
        br#"
[package]
name = "consumer"
version = "1.0.0"
targets = ["x86_64-linux-gnu"]
[registries.ports]
protocol = "vcpkg"
url = "https://ports.example/"
index = "ports"
overlay = "reviewed"
[dependencies]
"vcpkg/demo" = { version = "1", registry = "ports" }
"vcpkg/tool" = { version = "2", registry = "ports" }
"vcpkg/app" = { version = ">=1", registry = "ports" }
"#,
    );
    let dorn = |args: &[&str]| {
        let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dorn"));
        command
            .current_dir(path)
            .args(["--offline", "--cache-dir", "cache"])
            .args(args);
        command
    };
    dorn(&["lock"]).assert().success();
    let text = fs::read_to_string(path.join("dorn.lock")).unwrap();
    let lock = dorn_lockfile::Lockfile::from_str(&text).unwrap();
    let checksum = |name: &str| {
        let package = lock
            .packages
            .iter()
            .find(|package| package.name.to_string() == name)
            .unwrap();
        (package.version.to_string(), package.checksum)
    };
    assert_eq!(
        checksum("vcpkg/demo"),
        ("1.0.0+port.1".into(), Some(dorn_core::Digest::of(upstream)))
    );
    assert_eq!(
        checksum("vcpkg/tool"),
        ("2.0.0".into(), Some(dorn_core::Digest::of(reviewed)))
    );
    assert!(checksum("vcpkg/app").0.starts_with("1.0.0"));
    assert!(!text.contains("vcpkg/broken"));
    let roots = fs::read_dir(path.join("cache/roots"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<String>();
    assert!(
        roots.contains(&dorn_core::Digest::of(upstream).to_string()),
        "{roots}"
    );
    dorn(&["lock", "--locked"]).assert().success();
    assert_eq!(fs::read_to_string(path.join("dorn.lock")).unwrap(), text);

    let cas = dorn_cas::LocalCas::open(path.join("cache/cas")).unwrap();
    write("reviewed/tool.tar.gz", b"tampered");
    dorn(&["fetch", "--target", "x86_64-linux-gnu"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("checksum mismatch"));
    write("reviewed/tool.tar.gz", reviewed);
    dorn(&["fetch", "--target", "x86_64-linux-gnu"])
        .assert()
        .success();
    cas.verify(&dorn_core::Digest::of(upstream)).unwrap();
    cas.verify(&dorn_core::Digest::of(reviewed)).unwrap();

    // A new port-version is a lock change, never silently reused.
    write("ports/versions/d-/demo.json", versions(2).as_bytes());
    write(
        "ports/ports/demo/vcpkg.json",
        br#"{"name":"demo","version-semver":"1.0.0","port-version":2}"#,
    );
    dorn(&["lock", "--locked"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("would change"));
}

#[test]
fn workspace_root_and_member_share_a_vcpkg_registry() {
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    for name in ["member/ports/versions", "member/reviewed/index"] {
        fs::create_dir_all(path.join(name)).unwrap();
    }
    fs::write(
        path.join("member/reviewed/config.toml"),
        "index = 1\nprotocol = 'dorn'\nurl = 'https://reviewed.example/'\n",
    )
    .unwrap();
    let manifest = |name: &str, under: &str, workspace: &str| {
        format!(
            "{workspace}[package]\nname = \"{name}\"\nversion = \"1.0.0\"\ntargets = [\"x86_64-linux-gnu\"]\n[registries.ports]\nprotocol = \"vcpkg\"\nurl = \"https://ports.example/\"\nindex = \"{under}ports\"\noverlay = \"{under}reviewed\"\n"
        )
    };
    fs::write(
        path.join("dorn.toml"),
        manifest("root", "member/", "[workspace]\nmembers = [\"member\"]\n"),
    )
    .unwrap();
    fs::write(path.join("member/dorn.toml"), manifest("member", "", "")).unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .current_dir(path)
        .args(["--offline", "--cache-dir", "cache", "lock"])
        .assert()
        .success();
}

#[test]
fn completions_generates_scripts_for_all_supported_shells() {
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
            .args(["completions", shell])
            .assert()
            .success()
            .stdout(predicate::str::contains("dorn"));
    }
    let temp = tempfile::tempdir().unwrap();
    let invalid = temp.path().join("config.toml");
    std::fs::write(&invalid, "color = \"nevr\"\n").unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .env("DORN_CONFIG", &invalid)
        .env("DORN_OFFLINE", "maybe")
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("dorn"));
}

#[cfg(target_os = "linux")]
#[test]
fn stdout_write_failures_are_reported_not_panics() {
    for args in [
        &["completions", "bash"][..],
        &["config"],
        &["config", "--json"],
    ] {
        let output = std::process::Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
            .args(args)
            .stdout(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open("/dev/full")
                    .unwrap(),
            )
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("could not write"), "{stderr}");
        assert!(!stderr.contains("panicked"), "{stderr}");
    }
}

#[test]
fn config_command_reports_precedence_and_supports_json() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("config.toml");
    let cfg_cache = temp.path().join("cfg-cache");
    std::fs::write(
        &cfg_path,
        format!(
            "cache-dir = {:?}\noffline = true\ncolor = \"never\"\n",
            cfg_cache
        ),
    )
    .unwrap();

    // Config file values apply when CLI/env do not override.
    let output = Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .env("DORN_CONFIG", &cfg_path)
        .env_remove("DORN_HOME")
        .env_remove("DORN_OFFLINE")
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .args(["config", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let doc: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(doc["config_loaded"], true);
    assert_eq!(doc["cache_source"], "config-file");
    assert_eq!(doc["offline"], true);
    assert_eq!(doc["offline_source"], "config-file");
    assert_eq!(doc["color"], "never");
    assert_eq!(doc["color_source"], "config-file");

    // CLI flags override config file and env.
    let cli_cache = temp.path().join("cli-cache");
    let output = Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .env("DORN_CONFIG", &cfg_path)
        .env("DORN_HOME", temp.path().join("env-cache"))
        .args([
            "--cache-dir",
            cli_cache.to_str().unwrap(),
            "--color",
            "always",
            "config",
            "--json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let doc: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(doc["cache_source"], "cli");
    assert_eq!(doc["color"], "always");
    assert_eq!(doc["color_source"], "cli");

    // Text output is readable.
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .env("DORN_CONFIG", &cfg_path)
        .arg("config")
        .assert()
        .success()
        .stdout(predicate::str::contains("cache-dir:"))
        .stdout(predicate::str::contains("offline: true"));
}

#[test]
fn config_rejects_unknown_keys_and_prints_actionable_hint() {
    let temp = tempfile::tempdir().unwrap();
    let cfg_path = temp.path().join("config.toml");
    std::fs::write(&cfg_path, "solver = \"pubgrub\"\n").unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .env("DORN_CONFIG", &cfg_path)
        .args(["--color", "never", "config"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid configuration"))
        .stderr(predicate::str::contains(
            "hint: supported keys in config.toml",
        ));
}

#[test]
fn error_diagnostics_include_hints_and_respect_color_flags() {
    let temp = tempfile::tempdir().unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .current_dir(temp.path())
        .args(["--color", "never", "fetch", "--cache-dir", "cache"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("error: lockfile"))
        .stderr(predicate::str::contains("hint: run `dorn lock`"))
        .stderr(predicate::str::contains("\x1b[").not());

    Command::new(assert_cmd::cargo::cargo_bin!("dorn"))
        .current_dir(temp.path())
        .args(["--color", "always", "fetch", "--cache-dir", "cache"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("\x1b[1;31merror:\x1b[0m"))
        .stderr(predicate::str::contains("\x1b[1;36mhint:\x1b[0m"));
}
