use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use dorn_index::{MANIFEST_PATH, Manifest, SIGNATURES_PATH, package_index_path};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dorn-index"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn bad(output: Output, message: &str) {
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(message), "{stderr}");
}

fn copy(source: &Path, target: &Path) {
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn fixture_build_sign_verify_and_tamper_detection() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/canonical");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("packages")).unwrap();
    copy(&fixture.join("packages"), &root.join("packages"));
    let original = fs::read(fixture.join(MANIFEST_PATH)).unwrap();
    let manifest = Manifest::parse(&original).unwrap();
    for name in manifest.packages.keys() {
        let dir = root.join("packages").join(name.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::copy(
            fixture.join(package_index_path(name)),
            dir.join("index.json"),
        )
        .unwrap();
    }
    let build = [
        "build",
        "--registry",
        &manifest.registry,
        "--sequence",
        "7",
        "--issued-at",
        "1735689600",
        "--expires-at",
        "1735776000",
    ];
    ok(cli(root, &build));
    assert_eq!(fs::read(root.join(MANIFEST_PATH)).unwrap(), original);
    for name in manifest.packages.keys() {
        let path = package_index_path(name);
        assert_eq!(
            fs::read(root.join(&path)).unwrap(),
            fs::read(fixture.join(path)).unwrap()
        );
    }
    fs::write(root.join("test.seed"), [42; 32]).unwrap();
    let pin = include_str!("fixtures/TEST-KEY.txt")
        .lines()
        .find_map(|line| line.strip_prefix("pin: "))
        .unwrap();
    fs::write(root.join("test.pin"), pin).unwrap();
    ok(cli(root, &["sign", "--key", "test.seed"]));
    let signature = fs::read(root.join(SIGNATURES_PATH)).unwrap();
    assert_eq!(signature, fs::read(fixture.join(SIGNATURES_PATH)).unwrap());
    ok(cli(root, &build));
    assert_eq!(fs::read(root.join(SIGNATURES_PATH)).unwrap(), signature);
    let verify = [
        "validate",
        "--registry",
        &manifest.registry,
        "--trusted-key",
        "test.pin",
        "--now",
        "1735689600",
    ];
    ok(cli(root, &verify));

    let shard = root.join(package_index_path(manifest.packages.keys().next().unwrap()));
    fs::remove_file(&shard).unwrap();
    bad(cli(root, &verify), "base.json");
    fs::write(shard, b"tampered\n").unwrap();
    bad(cli(root, &verify), "stale or tampered generated file");
    ok(cli(root, &build));
    let extra = root.join("index/v2/extra.json");
    fs::write(&extra, b"{}\n").unwrap();
    bad(cli(root, &verify), "extra generated file");
    fs::remove_file(extra).unwrap();

    ok(cli(
        root,
        &[
            "keygen",
            "--key",
            "generated.seed",
            "--public-key",
            "generated.pin",
        ],
    ));
    bad(
        cli(
            root,
            &[
                "keygen",
                "--key",
                "generated.seed",
                "--public-key",
                "generated.pin",
            ],
        ),
        "refusing to overwrite",
    );
    ok(cli(root, &["sign", "--key", "generated.seed"]));
    bad(cli(root, &verify), "no valid signature");
    let mut rotated = verify;
    rotated[4] = "generated.pin";
    ok(cli(root, &rotated));
}
