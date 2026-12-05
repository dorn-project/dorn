use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use dorn_cache::{BinaryCache, LocalBinaryCache};
use dorn_cas::LocalCas;
use dorn_core::{Os, PackageName, Target};
use dorn_install::{InstallRequest, validate_prefix};

use crate::{Error, paths::CachePaths};

use super::{build, lock::project_dir};

fn display_path(path: &Path) -> Cow<'_, str> {
    let text = path.to_string_lossy();
    if cfg!(windows)
        && text.strip_prefix(r"\\?\").is_some_and(|rest| {
            matches!(
                rest.as_bytes(),
                [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]
            )
        })
    {
        return match text {
            Cow::Borrowed(text) => Cow::Borrowed(&text[4..]),
            Cow::Owned(mut text) => {
                text.drain(..4);
                Cow::Owned(text)
            }
        };
    }
    text
}

pub(super) fn default_prefix(dorn_dir: &Path, target: &Target) -> PathBuf {
    if *target == Target::host() {
        dorn_dir.join("prefix")
    } else {
        dorn_dir
            .join("targets")
            .join(target.to_string())
            .join("prefix")
    }
}

pub(crate) fn prefix(
    manifest: &Path,
    explicit: Option<PathBuf>,
    paths: &CachePaths,
    target: &Target,
) -> Result<PathBuf, Error> {
    let prefix = match explicit {
        Some(path) => path,
        None => std::path::absolute(default_prefix(&project_dir(manifest).join(".dorn"), target))
            .map_err(dorn_install::Error::Io)
            .map_err(Box::new)?,
    };
    validate_prefix(&prefix, &paths.root)
        .map_err(Box::new)
        .map_err(Into::into)
}

pub(crate) fn run(
    manifest: &Path,
    prefix: PathBuf,
    paths: &CachePaths,
    target: Target,
    profile: &str,
    verify: bool,
    policy: build::BuildPolicy,
) -> Result<(), Error> {
    if verify {
        dorn_install::verify(&prefix, &paths.root).map_err(Box::new)?;
        return Ok(());
    }
    let cas = LocalCas::open(&paths.cas)?;
    let windows = target.os == Os::Windows;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let mut packages = Vec::new();
    for unit in build::build(manifest, target, profile, paths, &cache, policy)? {
        let manifest = cache
            .lookup(&unit.key)
            .map_err(dorn_build::Error::from)
            .map_err(Box::new)?
            .ok_or_else(|| Box::new(dorn_build::Error::MissingBinary(unit.package.clone())))?;
        packages.push((unit.package, manifest));
    }
    let receipts = dorn_install::install(
        &cas,
        &InstallRequest {
            prefix: prefix.clone(),
            cache_root: paths.root.clone(),
            packages,
            strategies: Vec::new(),
        },
    )
    .map_err(Box::new)?;
    let mut has_dlls = false;
    for receipt in receipts {
        has_dlls |= windows
            && receipt.files.iter().any(|file| {
                file.path.starts_with("bin/")
                    && Path::new(&file.path)
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
            });
        println!(
            "installed {} {} -> {}",
            receipt.package.name,
            receipt.package.version,
            display_path(&prefix)
        );
    }
    if has_dlls {
        println!(
            "Add to PATH to run programs using these DLLs: {}",
            display_path(&prefix.join("bin"))
        );
    }
    Ok(())
}

pub(crate) fn uninstall(
    prefix: &Path,
    paths: &CachePaths,
    package: &PackageName,
) -> Result<(), Error> {
    let modified = dorn_install::uninstall(prefix, &paths.root, package).map_err(Box::new)?;
    if modified.is_empty() {
        Ok(())
    } else {
        Err(Box::new(dorn_install::Error::Drift(modified)).into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn display_path_only_strips_verbatim_drive_roots() {
        assert_eq!(display_path(Path::new(r"\\?\C:\prefix")), r"C:\prefix");
        for path in [
            "",
            r"C:\prefix",
            r"\\?\UNC\server\share",
            r"\\?\Volume{test}\",
        ] {
            assert_eq!(display_path(Path::new(path)), path);
        }
    }
}
