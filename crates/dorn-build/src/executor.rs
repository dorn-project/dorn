use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use dorn_abi::AbiProfile;
use dorn_cache::{ArtifactManifest, BinaryCache, BuildKey, LocalBinaryCache};
use dorn_core::{Digest, PackageId, Target};
use dorn_planner::{Action, Plan};
use dorn_toolchain::{ProbeEnv, Toolchain};

use crate::{
    BuildBackend, BuildContext, Error,
    staging::{SourceSidecars, stage_source_with},
};

pub struct ExecutionContext<'a> {
    pub cache: &'a LocalBinaryCache<'a>,
    pub source_checksums: &'a BTreeMap<PackageId, Digest>,
    /// Verified Git registry sidecars, keyed like `source_checksums`.
    pub sidecars: &'a BTreeMap<PackageId, SourceSidecars>,
    pub build_root: &'a Path,
    pub staging_root: &'a Path,
    pub backends: &'a BTreeMap<PackageId, &'a dyn BuildBackend>,
    pub toolchain: &'a Toolchain,
    pub abi: &'a AbiProfile,
    pub env: &'a ProbeEnv,
    pub jobs: usize,
    pub allow_unsandboxed: bool,
}

pub fn execute(plan: &Plan, ctx: &ExecutionContext<'_>) -> Result<(), Error> {
    let host = Target::host();
    let build_root = std::path::absolute(ctx.build_root)?;
    let staging = std::path::absolute(ctx.staging_root)?;
    fs::create_dir_all(&staging)?;

    let waves = build_waves(plan)?;

    for wave in waves {
        let total_jobs = ctx.jobs.max(1);
        // Keep intra-unit parallelism >= 4 when enough cores exist so large
        // C/C++ packages do not serialize the tail of a wide wave at `-j 1`.
        let max_workers = (total_jobs / 4).max(2).min(total_jobs);
        let workers = max_workers.min(wave.len());
        if workers <= 1 {
            for index in wave {
                execute_unit(plan, index, ctx, &host, &build_root, &staging, total_jobs)?;
            }
            continue;
        }
        let next = AtomicUsize::new(0);
        let failed = AtomicBool::new(false);
        let first_error: Mutex<Option<Error>> = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    while !failed.load(Ordering::Relaxed) {
                        let slot = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&index) = wave.get(slot) else {
                            break;
                        };
                        let remaining = wave.len().saturating_sub(slot);
                        let unit_jobs = total_jobs.div_ceil(remaining.min(workers)).max(1);
                        if let Err(err) =
                            execute_unit(plan, index, ctx, &host, &build_root, &staging, unit_jobs)
                        {
                            failed.store(true, Ordering::Relaxed);
                            let mut err_slot =
                                first_error.lock().unwrap_or_else(|e| e.into_inner());
                            if err_slot.is_none() {
                                *err_slot = Some(err);
                            }
                            break;
                        }
                    }
                });
            }
        });
        if let Some(err) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
            return Err(err);
        }
    }
    Ok(())
}

fn build_waves(plan: &Plan) -> Result<Vec<Vec<usize>>, Error> {
    let mut depth = vec![0usize; plan.units.len()];
    let mut waves: Vec<Vec<usize>> = Vec::new();
    for (index, unit) in plan.units.iter().enumerate() {
        if matches!(unit.action, Action::FetchBinary { .. }) {
            continue;
        }
        let mut level = 0usize;
        for &dep in &unit.deps {
            if dep >= index {
                return Err(Error::InvalidDependency {
                    unit: index,
                    dependency: dep,
                });
            }
            if !matches!(plan.units[dep].action, Action::FetchBinary { .. }) {
                level = level.max(depth[dep] + 1);
            }
        }
        depth[index] = level;
        if waves.len() <= level {
            waves.resize_with(level + 1, Vec::new);
        }
        waves[level].push(index);
    }
    Ok(waves)
}

fn execute_unit(
    plan: &Plan,
    index: usize,
    ctx: &ExecutionContext<'_>,
    host: &Target,
    build_root: &Path,
    staging: &Path,
    jobs: usize,
) -> Result<(), Error> {
    let unit = &plan.units[index];
    let backend = ctx
        .backends
        .get(&unit.package)
        .ok_or_else(|| Error::Recipe(format!("missing backend for {:?}", unit.package)))?;
    backend.validate_target(host, &ctx.toolchain.target)?;
    let mut visited = BTreeSet::new();
    let mut deps = unit.deps.clone();
    let mut prefixes = Vec::new();
    let mut cursor = 0;
    while let Some(&dep) = deps.get(cursor) {
        cursor += 1;
        if dep >= index {
            return Err(Error::InvalidDependency {
                unit: index,
                dependency: dep,
            });
        }
        if visited.insert(dep) {
            let dependency = &plan.units[dep];
            prefixes.push(materialize_prefix(
                ctx.cache,
                build_root,
                &dependency.package,
                &dependency.key,
            )?);
            deps.extend(&dependency.deps);
        }
    }
    let archive = ctx
        .source_checksums
        .get(&unit.package)
        .ok_or_else(|| Error::MissingSource(unit.package.clone()))?;
    let key = unit.key.hex();
    let source = staging.join(&key);
    let build = build_root.join(&key);
    let build_dir = build.join("build");
    let install_dir = build.join("install");
    for dir in [&source, &build_dir, &install_dir] {
        match fs::remove_dir_all(dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let sidecars = ctx.sidecars.get(&unit.package);
    let source_dir = stage_source_with(ctx.cache.cas, archive, &source, sidecars)?;
    fs::create_dir_all(&install_dir)?;
    let context = BuildContext {
        package: unit.package.clone(),
        source_dir,
        build_dir,
        install_dir,
        toolchain: ctx.toolchain.clone(),
        host: host.clone(),
        abi: ctx.abi.clone(),
        profile: unit.config.profile.clone(),
        options: unit.config.options.clone(),
        dependency_prefixes: prefixes,
        env: ctx.env.clone(),
        jobs,
        allow_unsandboxed: ctx.allow_unsandboxed,
        recipe: sidecars.and_then(|sidecars| sidecars.recipe.clone()),
    };
    let non_hermetic = backend.non_hermetic(&context)?;
    backend.configure(&context)?;
    backend.build(&context)?;
    backend.install(&context)?;
    if let Some(option) = context.options.get("dorn.vcpkg-copyright") {
        install_copyright(&context.source_dir, &context.install_dir, option)?;
    }
    let mut manifest = ArtifactManifest::capture(ctx.cache.cas, &context.install_dir)?;
    manifest.non_hermetic = non_hermetic;
    ctx.cache.store(&unit.key, &manifest)?;
    ctx.cache.record_abi(&unit.key_input, ctx.abi)?;
    Ok(())
}

fn install_copyright(source: &Path, install: &Path, option: &str) -> Result<(), Error> {
    let invalid = |message: &str| Error::Recipe(format!("vcpkg copyright: {message}"));
    let (port, files, comment): (String, Vec<String>, Option<String>) =
        serde_json::from_str(option).map_err(|err| invalid(&err.to_string()))?;
    dorn_cache::validate_path(&port).map_err(|err| invalid(&err.to_string()))?;
    if port.contains('/') || files.is_empty() {
        return Err(invalid("expected a single port name and at least one file"));
    }
    let root = source.canonicalize()?;
    let mut output = Vec::new();
    let comment = comment.filter(|text| !text.is_empty());
    if let Some(comment) = &comment {
        writeln!(output, "{comment}\n")?;
    }
    for path in &files {
        dorn_cache::validate_path(path).map_err(|err| invalid(&err.to_string()))?;
        let input = root.join(path).canonicalize()?;
        if !input.starts_with(&root) || !input.is_file() {
            return Err(invalid(&format!("expected an archive file: {path}")));
        }
        let bytes = fs::read(input)?;
        if files.len() > 1 {
            let name = path.rsplit('/').next().unwrap_or(path);
            writeln!(output, "{name}:\n")?;
        }
        if files.len() == 1 && comment.is_none() {
            output.extend(bytes);
        } else {
            for line in bytes.split_inclusive(|&byte| byte == b'\n') {
                if let Some(line) = line.strip_suffix(b"\r\n") {
                    output.extend_from_slice(line);
                    output.push(b'\n');
                } else {
                    output.extend_from_slice(line);
                }
            }
        }
        if files.len() > 1 {
            output.extend_from_slice(b"\n\n");
        }
    }
    let mut dest = install.to_path_buf();
    if !fs::symlink_metadata(&dest)?.is_dir() {
        return Err(invalid(&format!(
            "expected an install directory: {}",
            dest.display()
        )));
    }
    for part in ["share", &port] {
        dest.push(part);
        match fs::create_dir(&dest) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&dest)?.is_dir() {
                    return Err(invalid(&format!(
                        "expected an install directory: {}",
                        dest.display()
                    )));
                }
            }
            Err(err) => return Err(err.into()),
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(&dest)?;
    file.write_all(&output)?;
    file.persist(dest.join("copyright"))
        .map_err(|err| err.error)?;
    Ok(())
}

fn materialize_prefix(
    cache: &LocalBinaryCache<'_>,
    build: &Path,
    package: &PackageId,
    key: &BuildKey,
) -> Result<PathBuf, Error> {
    let root = build.join(key.hex());
    let prefix = root.join("prefix");
    if prefix.is_dir() {
        return Ok(prefix);
    }
    let manifest = cache
        .lookup(key)?
        .ok_or_else(|| Error::MissingBinary(package.clone()))?;
    fs::create_dir_all(&root)?;
    let temp = tempfile::tempdir_in(root)?;
    let layout = manifest.layout(!cfg!(unix))?;
    for directory in layout.directories {
        fs::create_dir_all(temp.path().join(directory))?;
    }
    for (path, file) in layout.files {
        let destination = temp.path().join(path);
        if let Some(dir) = destination.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut copied = File::create_new(destination)?;
        if file.needs_relocation && layout.text_metadata.contains(file.path.as_str()) {
            let bytes = cache.cas.read(&file.digest)?;
            let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
            let relocated = manifest.relocate_text(text, &prefix).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid relocation metadata for {:?}", file.path),
                )
            })?;
            copied.write_all(relocated.as_bytes())?;
        } else {
            let actual = Digest::copy(File::open(cache.cas.path(&file.digest))?, &copied)?;
            if file.digest != actual {
                return Err(dorn_cas::Error::Corrupt {
                    expected: file.digest,
                    actual,
                }
                .into());
            }
        }
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            let mode = copied.metadata()?.permissions().mode();
            copied.set_permissions(fs::Permissions::from_mode(mode | 0o111))?;
        }
    }
    #[cfg(unix)]
    for link in layout.symlinks {
        let destination = temp.path().join(&link.path);
        if let Some(dir) = destination.parent() {
            fs::create_dir_all(dir)?;
        }
        std::os::unix::fs::symlink(&link.target, destination)?;
    }
    match fs::rename(temp.path(), &prefix) {
        Ok(()) => Ok(prefix),
        Err(_) if prefix.is_dir() => Ok(prefix),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use dorn_cache::{ArtifactFile, BuildKeyInput};
    use dorn_cas::LocalCas;
    use dorn_core::{SourceId, Version};

    use super::*;

    #[test]
    fn installs_vcpkg_copyright_in_order() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("src");
        let install = temp.path().join("install");
        fs::create_dir_all(source.join("docs")).unwrap();
        fs::create_dir(&install).unwrap();
        fs::write(source.join("LICENSE"), b"first\r\n").unwrap();
        fs::write(source.join("docs/COPYING"), b"second").unwrap();
        let output = install.join("share/demo/copyright");
        for (files, comment, expected) in [
            (&["LICENSE"][..], None, "first\r\n"),
            (&["LICENSE"][..], Some("Notes"), "Notes\n\nfirst\n"),
            (
                &["LICENSE", "docs/COPYING"][..],
                Some("Notes"),
                "Notes\n\nLICENSE:\n\nfirst\n\n\nCOPYING:\n\nsecond\n\n",
            ),
        ] {
            let option = serde_json::to_string(&("demo", files, comment)).unwrap();
            install_copyright(&source, &install, &option).unwrap();
            assert_eq!(fs::read(&output).unwrap(), expected.as_bytes());
        }
    }

    #[test]
    fn rejects_invalid_vcpkg_copyright_paths() {
        let temp = tempfile::tempdir().unwrap();
        for (port, files) in [
            ("demo", &[][..]),
            ("../outside", &["LICENSE"][..]),
            ("demo", &["../LICENSE"][..]),
            ("demo", &["missing"][..]),
        ] {
            let option = serde_json::to_string(&(port, files, None::<&str>)).unwrap();
            assert!(install_copyright(temp.path(), temp.path(), &option).is_err());
            assert!(!temp.path().join("share").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_vcpkg_copyright_symlink_escapes() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("src");
        let install = temp.path().join("install");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&install).unwrap();
        let external = temp.path().join("external");
        fs::write(&external, "private").unwrap();
        let license = source.join("LICENSE");
        std::os::unix::fs::symlink(&external, &license).unwrap();
        let option = r#"["demo",["LICENSE"],null]"#;
        assert!(install_copyright(&source, &install, option).is_err());
        fs::remove_file(&license).unwrap();
        fs::write(&license, "public").unwrap();
        std::os::unix::fs::symlink(temp.path(), install.join("share")).unwrap();
        assert!(install_copyright(&source, &install, option).is_err());
        assert!(!temp.path().join("demo").exists());
    }

    #[test]
    fn copies_verified_dependency_files_and_reuses_the_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(temp.path().join("cas")).unwrap();
        let cache = LocalBinaryCache {
            root: temp.path().join("cache"),
            cas: &cas,
        };
        let package = PackageId {
            name: "test".parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::default_registry(),
        };
        let key = BuildKey::compute(&BuildKeyInput {
            package: package.clone(),
            source_checksum: Digest::of(b"archive"),
            abi_fingerprint: Digest::of(b"abi"),
            options: BTreeMap::new(),
            dependency_keys: vec![],
        });
        let build = temp.path().join("build");
        assert!(matches!(
            materialize_prefix(&cache, &build, &package, &key),
            Err(Error::MissingBinary(_))
        ));
        let digest = cas.put_bytes(b"original").unwrap();
        cache
            .store(
                &key,
                &ArtifactManifest {
                    non_hermetic: false,
                    relocation_prefixes: vec![],
                    files: vec![ArtifactFile {
                        path: "lib/test.a".into(),
                        digest,
                        executable: false,
                        needs_relocation: false,
                    }],
                    ..ArtifactManifest::default()
                },
            )
            .unwrap();
        let prefix = materialize_prefix(&cache, &build, &package, &key).unwrap();
        assert_eq!(fs::read(prefix.join("lib/test.a")).unwrap(), b"original");
        fs::write(prefix.join("lib/test.a"), b"private copy").unwrap();
        assert_eq!(cas.read(&digest).unwrap(), b"original");
        assert_eq!(
            materialize_prefix(&cache, &build, &package, &key).unwrap(),
            prefix
        );
        assert_eq!(
            fs::read(prefix.join("lib/test.a")).unwrap(),
            b"private copy"
        );
    }

    #[test]
    #[cfg(unix)]
    fn relocates_dependency_metadata_exposed_by_a_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(temp.path().join("cas")).unwrap();
        let cache = LocalBinaryCache {
            root: temp.path().join("cache"),
            cas: &cas,
        };
        let package = PackageId {
            name: "test".parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::default_registry(),
        };
        let key = BuildKey::compute(&BuildKeyInput {
            package: package.clone(),
            source_checksum: Digest::of(b"archive"),
            abi_fingerprint: Digest::of(b"abi"),
            options: BTreeMap::new(),
            dependency_keys: vec![],
        });
        let staging = temp.path().join("producer");
        let pkgconfig = staging.join("lib/pkgconfig");
        fs::create_dir_all(&pkgconfig).unwrap();
        let staging = staging.canonicalize().unwrap();
        let contents = format!("prefix={}\n", staging.display());
        fs::write(pkgconfig.join("metadata"), &contents).unwrap();
        std::os::unix::fs::symlink("metadata", pkgconfig.join("test.pc")).unwrap();
        let manifest = ArtifactManifest::capture(&cas, &staging).unwrap();
        assert!(manifest.files[0].needs_relocation);
        cache.store(&key, &manifest).unwrap();
        fs::remove_dir_all(&staging).unwrap();

        let build = temp.path().canonicalize().unwrap().join("build");
        let prefix = materialize_prefix(&cache, &build, &package, &key).unwrap();
        assert_eq!(
            fs::read_to_string(prefix.join("lib/pkgconfig/test.pc")).unwrap(),
            format!("prefix={}\n", prefix.display())
        );
        assert_eq!(
            cas.read(&manifest.files[0].digest).unwrap(),
            contents.as_bytes()
        );
    }

    #[test]
    fn groups_independent_build_units_into_parallel_waves() {
        use dorn_planner::{BuildConfig, PlannedUnit};

        let unit = |name: &str, deps: Vec<usize>, fetch: bool| {
            let package = PackageId {
                name: name.parse().unwrap(),
                version: Version::new(1, 0, 0),
                source: SourceId::default_registry(),
            };
            let key_input = BuildKeyInput {
                package: package.clone(),
                source_checksum: Digest::of(name.as_bytes()),
                abi_fingerprint: Digest::of(b"abi"),
                options: BTreeMap::new(),
                dependency_keys: vec![],
            };
            let key = BuildKey::compute(&key_input);
            PlannedUnit {
                package,
                key,
                key_input,
                config: BuildConfig {
                    profile: "release".into(),
                    options: BTreeMap::new(),
                },
                deps,
                action: if fetch {
                    Action::FetchBinary { key }
                } else {
                    Action::BuildFromSource { key }
                },
            }
        };

        let plan = Plan {
            target: Target::host(),
            units: vec![
                unit("cached", vec![], true),
                unit("zlib", vec![0], false),
                unit("lz4", vec![], false),
                unit("app", vec![1, 2], false),
            ],
        };
        assert_eq!(build_waves(&plan).unwrap(), vec![vec![1, 2], vec![3]]);

        let bad = Plan {
            target: Target::host(),
            units: vec![unit("bad", vec![0], false)],
        };
        assert!(matches!(
            build_waves(&bad),
            Err(Error::InvalidDependency {
                unit: 0,
                dependency: 0
            })
        ));
    }
}
