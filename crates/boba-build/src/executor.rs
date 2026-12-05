use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use boba_abi::AbiProfile;
use boba_cache::{ArtifactManifest, BinaryCache, BuildKey, LocalBinaryCache};
use boba_core::{Digest, PackageId, Target};
use boba_planner::{Action, Plan};
use boba_toolchain::{ProbeEnv, Toolchain};

use crate::{BuildBackend, BuildContext, Error, staging::stage_source};

pub struct ExecutionContext<'a> {
    pub cache: &'a LocalBinaryCache<'a>,
    pub source_checksums: &'a BTreeMap<PackageId, Digest>,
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
    for (index, unit) in plan.units.iter().enumerate() {
        if matches!(unit.action, Action::FetchBinary { .. }) {
            continue;
        }
        let backend = ctx
            .backends
            .get(&unit.package)
            .ok_or_else(|| Error::Recipe(format!("missing backend for {:?}", unit.package)))?;
        backend.validate_target(&host, &ctx.toolchain.target)?;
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
                    &build_root,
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
        let source_dir = stage_source(ctx.cache.cas, archive, &source)?;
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
            jobs: ctx.jobs,
            allow_unsandboxed: ctx.allow_unsandboxed,
        };
        let non_hermetic = backend.non_hermetic(&context)?;
        backend.configure(&context)?;
        backend.build(&context)?;
        backend.install(&context)?;
        if let Some(option) = context.options.get("boba.vcpkg-copyright") {
            install_copyright(&context.source_dir, &context.install_dir, option)?;
        }
        let mut manifest = ArtifactManifest::capture(ctx.cache.cas, &context.install_dir)?;
        manifest.non_hermetic = non_hermetic;
        ctx.cache.store(&unit.key, &manifest)?;
        ctx.cache.record_abi(&unit.key_input, ctx.abi)?;
    }
    Ok(())
}

fn install_copyright(source: &Path, install: &Path, option: &str) -> Result<(), Error> {
    let invalid = |message: &str| Error::Recipe(format!("vcpkg copyright: {message}"));
    let (port, files, comment): (String, Vec<String>, Option<String>) =
        serde_json::from_str(option).map_err(|err| invalid(&err.to_string()))?;
    boba_cache::validate_path(&port).map_err(|err| invalid(&err.to_string()))?;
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
        boba_cache::validate_path(path).map_err(|err| invalid(&err.to_string()))?;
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
    for file in manifest.files {
        let destination = temp.path().join(file.path);
        if let Some(dir) = destination.parent() {
            fs::create_dir_all(dir)?;
        }
        let copied = File::create_new(destination)?;
        let actual = Digest::copy(File::open(cache.cas.path(&file.digest))?, &copied)?;
        if file.digest != actual {
            return Err(boba_cas::Error::Corrupt {
                expected: file.digest,
                actual,
            }
            .into());
        }
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            let mode = copied.metadata()?.permissions().mode();
            copied.set_permissions(fs::Permissions::from_mode(mode | 0o111))?;
        }
    }
    match fs::rename(temp.path(), &prefix) {
        Ok(()) => Ok(prefix),
        Err(_) if prefix.is_dir() => Ok(prefix),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use boba_cache::{ArtifactFile, BuildKeyInput};
    use boba_cas::LocalCas;
    use boba_core::{SourceId, Version};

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
}
