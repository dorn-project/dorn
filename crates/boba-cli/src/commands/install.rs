use std::path::{Path, PathBuf};

use boba_cache::{BinaryCache, LocalBinaryCache};
use boba_cas::LocalCas;
use boba_core::{PackageName, Target};
use boba_install::{InstallRequest, validate_prefix};

use crate::{Error, paths::CachePaths};

use super::{build, lock::project_dir};

fn prefix(
    manifest: &Path,
    explicit: Option<PathBuf>,
    paths: &CachePaths,
) -> Result<PathBuf, Error> {
    let prefix = match explicit {
        Some(path) => path,
        None => std::path::absolute(project_dir(manifest).join(".boba/prefix"))
            .map_err(boba_install::Error::Io)
            .map_err(Box::new)?,
    };
    validate_prefix(&prefix, &paths.root)
        .map_err(Box::new)
        .map_err(Into::into)
}

pub(crate) fn run(
    manifest: &Path,
    explicit: Option<PathBuf>,
    paths: &CachePaths,
    target: Target,
    profile: &str,
    verify: bool,
    policy: build::BuildPolicy,
) -> Result<(), Error> {
    let prefix = prefix(manifest, explicit, paths)?;
    if verify {
        boba_install::verify(&prefix, &paths.root).map_err(Box::new)?;
        return Ok(());
    }
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let mut packages = Vec::new();
    for unit in build::build(manifest, target, profile, paths, &cache, policy)? {
        let manifest = cache
            .lookup(&unit.key)
            .map_err(boba_build::Error::from)
            .map_err(Box::new)?
            .ok_or_else(|| Box::new(boba_build::Error::MissingBinary(unit.package.clone())))?;
        packages.push((unit.package, manifest));
    }
    let receipts = boba_install::install(
        &cas,
        &InstallRequest {
            prefix: prefix.clone(),
            cache_root: paths.root.clone(),
            packages,
            strategies: Vec::new(),
        },
    )
    .map_err(Box::new)?;
    for receipt in receipts {
        println!(
            "installed {} {} -> {}",
            receipt.package.name,
            receipt.package.version,
            prefix.display()
        );
    }
    Ok(())
}

pub(crate) fn uninstall(
    manifest: &Path,
    explicit: Option<PathBuf>,
    paths: &CachePaths,
    package: &PackageName,
) -> Result<(), Error> {
    let prefix = prefix(manifest, explicit, paths)?;
    let modified = boba_install::uninstall(&prefix, &paths.root, package).map_err(Box::new)?;
    if modified.is_empty() {
        Ok(())
    } else {
        Err(Box::new(boba_install::Error::Drift(modified)).into())
    }
}
