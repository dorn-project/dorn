use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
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
        let mut manifest = ArtifactManifest::capture(ctx.cache.cas, &context.install_dir)?;
        manifest.non_hermetic = non_hermetic;
        ctx.cache.store(&unit.key, &manifest)?;
        ctx.cache.record_abi(&unit.key_input, ctx.abi)?;
    }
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
