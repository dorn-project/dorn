use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use dorn_index::{MANIFEST_PATH, Manifest, PackageIndex, package_index_path};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dorn-index"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn published_releases_only_allow_yanks_and_additions() {
    let old = tempfile::tempdir().unwrap();
    let candidate = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/canonical");
    let mut shard = PackageIndex::parse(
        &fs::read(fixture.join("git-index/v1/packages/demo/wrapper.json")).unwrap(),
    )
    .unwrap();
    let mut second = shard.versions[0].clone();
    second.version = "1.1.0".parse().unwrap();
    shard.versions.push(second);
    for root in [old.path(), candidate.path()] {
        fs::create_dir_all(root.join("packages/demo/wrapper")).unwrap();
    }
    let input = "packages/demo/wrapper/index.json";
    let registry = "https://example.test/registry";
    let build = ["build", "--registry", registry];
    fs::write(old.path().join(input), shard.canonical_bytes().unwrap()).unwrap();
    ok(cli(old.path(), &build));
    let published = tempfile::tempdir().unwrap();
    let shard_path = package_index_path(&shard.name);
    let published_shard = published.path().join(&shard_path);
    fs::create_dir_all(published_shard.parent().unwrap()).unwrap();
    fs::copy(old.path().join(&shard_path), published_shard).unwrap();
    let mut signed_manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(old.path().join(MANIFEST_PATH)).unwrap()).unwrap();
    signed_manifest["sequence"] = 2.into();
    signed_manifest["issued_at"] = 1735689600.into();
    signed_manifest["expires_at"] = 1735776000.into();
    fs::write(
        published.path().join(MANIFEST_PATH),
        serde_json::to_vec(&signed_manifest).unwrap(),
    )
    .unwrap();
    let baseline = shard.clone();
    let previous = published.path().to_str().unwrap();
    let verify = ["verify", "--registry", registry, "--previous", previous];
    for (change, error) in [
        ("rewrite", "immutable except for yanked"),
        ("drop version", "published version 1.0.0 was removed"),
        ("drop package", "published package demo/wrapper was removed"),
    ] {
        match change {
            "rewrite" => {
                shard.versions[0].metadata.homepage = Some("https://example.test/new".into());
            }
            "drop version" => {
                shard.versions.remove(0);
            }
            _ => {}
        }
        for root in [old.path(), candidate.path()] {
            if change == "drop package" {
                fs::remove_file(root.join(input)).unwrap();
            } else {
                fs::write(root.join(input), shard.canonical_bytes().unwrap()).unwrap();
            }
        }
        bad(cli(old.path(), &build), error);
        let mut with_previous = build.to_vec();
        with_previous.extend(["--previous", previous]);
        bad(cli(candidate.path(), &with_previous), error);
        ok(cli(candidate.path(), &build));
        bad(cli(candidate.path(), &verify), error);
        fs::remove_dir_all(candidate.path().join(dorn_index::INDEX_PATH)).unwrap();
        shard = baseline.clone();
    }
    shard.versions[0].yanked = true;
    let mut third = shard.versions[0].clone();
    third.version = "1.2.0".parse().unwrap();
    shard.versions.push(third);
    fs::write(
        candidate.path().join(input),
        shard.canonical_bytes().unwrap(),
    )
    .unwrap();
    let mut with_previous = build.to_vec();
    with_previous.extend(["--previous", previous]);
    ok(cli(candidate.path(), &with_previous));
    ok(cli(candidate.path(), &verify));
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
fn fixture_build_verify_and_tamper_detection() {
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
    let build = ["build", "--registry", &manifest.registry];
    ok(cli(root, &build));
    assert_eq!(fs::read(root.join(MANIFEST_PATH)).unwrap(), original);
    for name in manifest.packages.keys() {
        let path = package_index_path(name);
        assert_eq!(
            fs::read(root.join(&path)).unwrap(),
            fs::read(fixture.join(path)).unwrap()
        );
    }
    ok(cli(root, &build));
    assert_eq!(fs::read(root.join(MANIFEST_PATH)).unwrap(), original);
    let verify = ["validate", "--registry", &manifest.registry];
    ok(cli(root, &verify));

    let base = PackageIndex::parse(&fs::read(root.join("packages/demo/base/index.json")).unwrap())
        .unwrap();
    let dir = root.join(dorn_index::release_dir(
        &base.name,
        &base.versions[0].version,
    ));
    for (original, miscapitalized) in [
        ("recipe.toml", "Recipe.toml"),
        ("patches/0001.patch", "patches/0001.PATCH"),
    ] {
        let exact_path = dir.join(original);
        let wrong_path = dir.join(miscapitalized);
        let spare_path = dir.join("renaming");
        fs::rename(&exact_path, &spare_path).unwrap();
        fs::rename(&spare_path, &wrong_path).unwrap();
        bad(
            cli(root, &verify),
            "missing sidecar with exact path spelling",
        );
        fs::rename(&wrong_path, &spare_path).unwrap();
        fs::rename(&spare_path, &exact_path).unwrap();
    }

    let shard = root.join(package_index_path(manifest.packages.keys().next().unwrap()));
    fs::remove_file(&shard).unwrap();
    bad(cli(root, &verify), "base.json");
    fs::write(shard, b"tampered\n").unwrap();
    bad(cli(root, &verify), "stale or tampered generated file");
    ok(cli(root, &build));
    let extra = root.join("git-index/v1/extra.json");
    fs::write(&extra, b"{}\n").unwrap();
    bad(cli(root, &verify), "extra generated file");
    fs::remove_file(extra).unwrap();
}
