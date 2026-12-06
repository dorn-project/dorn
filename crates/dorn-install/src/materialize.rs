use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::{self, Seek, Write},
    path::{Component, Path, PathBuf},
};

use dorn_cache::{ArtifactFile, ArtifactManifest};
use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageName};

use crate::{
    Error, InstallReceipt, InstallRequest, InstalledFile, LinkStrategy, choose_strategy, file_path,
};

const RECEIPTS: &str = ".dorn/receipts";

fn receipt_name(package: &PackageId) -> String {
    format!(
        "{}-{}.toml",
        package.name.to_string().replace('/', "__"),
        package.version
    )
}

fn resolve(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if fs::symlink_metadata(path).is_ok_and(|metadata| linked(&metadata)) {
                return Err(e);
            }
            let parent = path.parent().ok_or(e)?;
            let mut resolved = resolve(parent)?;
            match path.components().next_back() {
                Some(Component::ParentDir) => {
                    resolved.pop();
                }
                Some(Component::Normal(name)) => resolved.push(name),
                _ => {}
            }
            Ok(resolved)
        }
        Err(e) => Err(e),
    }
}

fn within(path: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let mut path = path.iter();
        root.iter().all(|part| {
            path.next()
                .is_some_and(|value| value.eq_ignore_ascii_case(part))
        })
    } else {
        path.starts_with(root)
    }
}

pub fn validate_prefix(prefix: &Path, cache_root: &Path) -> Result<PathBuf, Error> {
    if !prefix.is_absolute() {
        return Err(Error::Path(prefix.into()));
    }
    let prefix = resolve(prefix)?;
    let cache = resolve(&std::path::absolute(cache_root)?)?;
    if within(&prefix, &cache) || fs::symlink_metadata(&prefix).is_ok_and(|m| !m.is_dir()) {
        return Err(Error::Path(prefix));
    }
    Ok(prefix)
}

fn linked(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

#[derive(Clone, Copy, PartialEq)]
enum Leaf {
    File,
    Directory,
    Symlink,
    FileOrSymlink,
}

impl Leaf {
    fn installed(file: &InstalledFile) -> Self {
        match file.strategy {
            LinkStrategy::Symlink => Self::Symlink,
            _ => Self::File,
        }
    }
}

// None means missing; parent links and incompatible path components are conflicts.
fn inspect(root: &Path, relative: &Path, leaf: Leaf) -> Result<Option<Metadata>, Error> {
    let mut path = root.to_path_buf();
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !linked(&meta) => {
                if parts.peek().is_some() {
                    if meta.is_dir() {
                        continue;
                    }
                } else if (leaf == Leaf::Directory && meta.is_dir())
                    || (matches!(leaf, Leaf::File | Leaf::FileOrSymlink) && meta.is_file())
                {
                    return Ok(Some(meta));
                }
                return Err(Error::Conflict(vec![path]));
            }
            Ok(meta)
                if parts.peek().is_none()
                    && matches!(leaf, Leaf::Symlink | Leaf::FileOrSymlink)
                    && meta.is_symlink() =>
            {
                return Ok(Some(meta));
            }
            Ok(_) => return Err(Error::Conflict(vec![path])),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

fn receipts(prefix: &Path) -> Result<BTreeMap<String, InstallReceipt>, Error> {
    let relative = Path::new(RECEIPTS);
    let mut receipts = BTreeMap::new();
    if inspect(prefix, relative, Leaf::Directory)?.is_none() {
        return Ok(receipts);
    }
    let mut files = BTreeSet::new();
    for entry in fs::read_dir(prefix.join(relative))? {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("toml"))
        {
            continue;
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() || linked(&metadata) {
            return Err(Error::Receipt(path));
        }
        let receipt: InstallReceipt = toml::from_str(&fs::read_to_string(&path)?)?;
        let name = receipt_name(&receipt.package);
        if entry.file_name() != name.as_str() {
            return Err(Error::Receipt(path));
        }
        for file in &receipt.files {
            file_path(&file.path)?;
            if !files.insert(file.path.to_lowercase()) {
                return Err(Error::Receipt(path));
            }
        }
        if receipts
            .insert(name.to_ascii_lowercase(), receipt)
            .is_some()
        {
            return Err(Error::Receipt(path));
        }
    }
    Ok(receipts)
}

fn write_receipt(prefix: &Path, mut receipt: InstallReceipt) -> Result<InstallReceipt, Error> {
    receipt.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let dir = prefix.join(RECEIPTS);
    fs::create_dir_all(&dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    temp.write_all(toml::to_string(&receipt)?.as_bytes())?;
    temp.persist(dir.join(receipt_name(&receipt.package)))
        .map_err(|e| e.error)?;
    Ok(receipt)
}

pub fn install(cas: &LocalCas, req: &InstallRequest) -> Result<Vec<InstallReceipt>, Error> {
    install_with_link_copies(cas, req, !cfg!(unix))
}

fn install_with_link_copies(
    cas: &LocalCas,
    req: &InstallRequest,
    copy_links: bool,
) -> Result<Vec<InstallReceipt>, Error> {
    let prefix = validate_prefix(&req.prefix, &req.cache_root)?;
    validate_prefix(&prefix, cas.root())?;
    let cache = resolve(&std::path::absolute(&req.cache_root)?)?;
    let cas_root = resolve(&std::path::absolute(cas.root())?)?;
    let protected = |path: &Path| within(path, &cache) || within(path, &cas_root);
    if protected(&prefix.join(RECEIPTS)) {
        return Err(Error::Path(prefix.join(RECEIPTS)));
    }
    let mut installed = receipts(&prefix)?;
    let mut owners = BTreeMap::new();
    for receipt in installed.values() {
        for file in &receipt.files {
            owners.insert(file.path.to_lowercase(), (&receipt.package, file));
        }
    }
    let mut names = BTreeSet::new();
    let mut planned = BTreeMap::new();
    let mut directories = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let layouts = req
        .packages
        .iter()
        .map(|(_, manifest)| manifest.layout(copy_links))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Box::new)?;
    for ((package, _), layout) in req.packages.iter().zip(&layouts) {
        let name = receipt_name(package);
        let key = name.to_ascii_lowercase();
        if !names.insert(key.clone())
            || installed
                .get(&key)
                .is_some_and(|old| old.package != *package)
        {
            conflicts.insert(prefix.join(RECEIPTS).join(name));
        }
        for (link, target) in &layout.link_targets {
            let target = prefix.join(file_path(target)?);
            if within(&cache, &target) || within(&cas_root, &target) {
                conflicts.insert(prefix.join(link));
            }
        }
        for dir in &layout.directories {
            let relative = file_path(dir)?;
            let path = prefix.join(relative);
            if protected(&path) {
                conflicts.insert(path);
            }
            match inspect(&prefix, relative, Leaf::Directory) {
                Err(Error::Conflict(paths)) => conflicts.extend(paths),
                Err(e) => return Err(e),
                _ => {}
            }
            directories.insert(relative);
        }
        for (name, leaf) in layout.files.keys().map(|path| (path, Leaf::File)).chain(
            layout
                .symlinks
                .iter()
                .map(|link| (&link.path, Leaf::Symlink)),
        ) {
            let relative = file_path(name)?;
            let path = prefix.join(relative);
            let key = name.to_lowercase();
            let owner = owners.get(&key);
            if protected(&path)
                || owner.is_some_and(|(id, old)| *id != package || old.path != *name)
                || planned.insert(key, relative).is_some()
            {
                conflicts.insert(path);
                continue;
            }
            let leaf = if owner.is_some_and(|(_, old)| Leaf::installed(old) != leaf) {
                Leaf::FileOrSymlink
            } else {
                leaf
            };
            match inspect(&prefix, relative, leaf) {
                Ok(Some(_)) if owner.is_none() => {
                    conflicts.insert(path);
                }
                Err(Error::Conflict(paths)) => conflicts.extend(paths),
                Err(e) => return Err(e),
                _ => {}
            }
        }
    }
    for relative in &directories {
        if planned.contains_key(&relative.to_string_lossy().to_lowercase()) {
            conflicts.insert(prefix.join(relative));
        }
    }
    for relative in planned.values().chain(directories.iter()) {
        let path = relative.to_string_lossy().to_lowercase();
        if path
            .match_indices('/')
            .any(|(index, _)| planned.contains_key(&path[..index]))
        {
            conflicts.insert(prefix.join(relative));
        }
    }
    if !conflicts.is_empty() {
        return Err(Error::Conflict(conflicts.into_iter().collect()));
    }
    drop(owners);

    let mut output = Vec::new();
    let mut created_dirs = BTreeSet::new();
    for ((package, manifest), layout) in req.packages.iter().zip(layouts) {
        let mut receipt = installed
            .remove(&receipt_name(package).to_ascii_lowercase())
            .unwrap_or_else(|| InstallReceipt {
                package: package.clone(),
                files: Vec::new(),
            });
        let mut files: BTreeMap<_, _> = receipt
            .files
            .into_iter()
            .map(|file| (file.path.clone(), file))
            .collect();
        let mut staged = Vec::new();
        for dir in layout.directories {
            fs::create_dir_all(prefix.join(dir))?;
        }
        for (name, file) in layout.files {
            let path = prefix.join(&name);
            let parent = path.parent().ok_or_else(|| Error::Path(path.clone()))?;
            if created_dirs.insert(parent.to_path_buf()) {
                fs::create_dir_all(parent)?;
            }
            let strategies = if name == file.path {
                &req.strategies[..]
            } else {
                &[LinkStrategy::Copy]
            };
            let (temp, mut entry) = stage(
                cas,
                manifest,
                file,
                &prefix,
                parent,
                strategies,
                layout.text_metadata.contains(file.path.as_str()),
            )?;
            entry.path = name;
            staged.push((path, (temp, entry)));
        }
        #[cfg(unix)]
        for link in layout.symlinks {
            let path = prefix.join(&link.path);
            let parent = path.parent().ok_or_else(|| Error::Path(path.clone()))?;
            fs::create_dir_all(parent)?;
            let temp = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
            fs::remove_file(&temp)?;
            std::os::unix::fs::symlink(&link.target, &temp)?;
            staged.push((
                path,
                (
                    temp,
                    InstalledFile {
                        path: link.path.clone(),
                        digest: Digest::of(link.target.as_bytes()),
                        strategy: LinkStrategy::Symlink,
                    },
                ),
            ));
        }
        for (path, (temp, file)) in staged {
            if files.contains_key(&file.path) {
                temp.persist(&path).map_err(|e| e.error)?;
            } else {
                temp.persist_noclobber(&path).map_err(|e| e.error)?;
            }
            files.insert(file.path.clone(), file);
        }
        receipt.files = files.into_values().collect();
        output.push(write_receipt(&prefix, receipt)?);
    }
    Ok(output)
}

fn stage(
    cas: &LocalCas,
    manifest: &ArtifactManifest,
    file: &ArtifactFile,
    prefix: &Path,
    parent: &Path,
    strategies: &[LinkStrategy],
    text_metadata: bool,
) -> Result<(tempfile::TempPath, InstalledFile), Error> {
    let source = cas.path(&file.digest);
    let mut digest = file.digest;
    let preferred = choose_strategy(file, strategies);
    if preferred == LinkStrategy::Hardlink {
        cas.verify(&digest)?;
        if can_hardlink(&fs::metadata(&source)?, file.executable) {
            let path = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
            fs::remove_file(&path)?;
            if fs::hard_link(&source, &path).is_ok() {
                return Ok((
                    path,
                    InstalledFile {
                        path: file.path.clone(),
                        digest,
                        strategy: LinkStrategy::Hardlink,
                    },
                ));
            }
        }
    }
    let copy = tempfile::NamedTempFile::new_in(parent)?;
    let input = File::open(&source)?;
    #[cfg(target_os = "linux")]
    let strategy = if preferred == LinkStrategy::Reflink {
        match rustix::fs::ioctl_ficlone(copy.as_file(), &input) {
            Ok(()) => LinkStrategy::Reflink,
            Err(
                rustix::io::Errno::OPNOTSUPP
                | rustix::io::Errno::XDEV
                | rustix::io::Errno::NOTTY
                | rustix::io::Errno::NOSYS,
            ) => LinkStrategy::Copy,
            Err(error) => return Err(io::Error::from(error).into()),
        }
    } else {
        LinkStrategy::Copy
    };
    #[cfg(target_os = "macos")]
    let (copy, strategy) = if preferred == LinkStrategy::Reflink {
        macos_clone(copy, parent, |dir, name| {
            rustix::fs::fclonefileat(&input, dir, name, rustix::fs::CloneFlags::NOOWNERCOPY)
        })?
    } else {
        (copy, LinkStrategy::Copy)
    };
    #[cfg(windows)]
    let (copy, strategy) = if preferred == LinkStrategy::Reflink {
        if reflink_copy::reflink_file(&input, copy.as_file()).is_ok() {
            (copy, LinkStrategy::Reflink)
        } else {
            (tempfile::NamedTempFile::new_in(parent)?, LinkStrategy::Copy)
        }
    } else {
        (copy, LinkStrategy::Copy)
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let strategy = LinkStrategy::Copy;
    let mut copy = copy;
    #[cfg(windows)]
    let actual = {
        if strategy == LinkStrategy::Copy {
            let mut input = input;
            input.rewind()?;
            io::copy(&mut input, &mut copy)?;
        }
        copy.rewind()?;
        Digest::copy(copy.as_file(), io::sink())?
    };
    #[cfg(not(windows))]
    let actual = if strategy == LinkStrategy::Reflink {
        Digest::copy(copy.as_file(), io::sink())?
    } else {
        Digest::copy(input, &mut copy)?
    };
    if actual != digest {
        return Err(dorn_cas::Error::Corrupt {
            expected: digest,
            actual,
        }
        .into());
    }
    if file.needs_relocation && text_metadata {
        let mut text = String::new();
        copy.rewind()?;
        io::Read::read_to_string(&mut copy, &mut text)?;
        let dest = prefix
            .to_str()
            .ok_or_else(|| Error::Relocation(prefix.into()))?;
        let dest = if cfg!(windows) {
            dest.strip_prefix(r"\\?\UNC\")
                .map(|tail| format!("//{tail}"))
                .unwrap_or_else(|| dest.trim_start_matches(r"\\?\").to_owned())
                .replace('\\', "/")
        } else {
            dest.to_owned()
        };
        let mut remaining = text.as_str();
        let mut relocated = String::new();
        let mut found = false;
        while let Some((offset, old)) = manifest
            .relocation_prefixes
            .iter()
            .filter(|old| !old.is_empty())
            .filter_map(|old| remaining.find(old).map(|offset| (offset, old)))
            .min_by_key(|(offset, old)| (*offset, std::cmp::Reverse(old.len())))
        {
            found = true;
            relocated.push_str(&remaining[..offset]);
            relocated.push_str(&dest);
            remaining = &remaining[offset + old.len()..];
        }
        if !found {
            return Err(Error::Relocation(file.path.clone().into()));
        }
        relocated.push_str(remaining);
        copy.rewind()?;
        copy.as_file().set_len(0)?;
        copy.write_all(relocated.as_bytes())?;
        digest = Digest::of(relocated.as_bytes());
    }
    #[cfg(unix)]
    if file.executable {
        use std::os::unix::fs::PermissionsExt;
        let mode = copy.as_file().metadata()?.permissions().mode();
        copy.as_file()
            .set_permissions(fs::Permissions::from_mode(mode | 0o111))?;
    }
    Ok((
        copy.into_temp_path(),
        InstalledFile {
            path: file.path.clone(),
            digest,
            strategy,
        },
    ))
}

#[cfg(target_os = "macos")]
fn macos_clone(
    copy: tempfile::NamedTempFile,
    parent: &Path,
    clone: impl FnOnce(&File, &Path) -> rustix::io::Result<()>,
) -> io::Result<(tempfile::NamedTempFile, LinkStrategy)> {
    use std::os::unix::fs::PermissionsExt;

    // clonefile requires a nonexistent destination; create it in a private directory.
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let name = Path::new("clone");
    match clone(&File::open(dir.path())?, name) {
        Ok(()) => {}
        Err(
            rustix::io::Errno::NOTSUP
            | rustix::io::Errno::OPNOTSUPP
            | rustix::io::Errno::XDEV
            | rustix::io::Errno::NOSYS,
        ) => return Ok((copy, LinkStrategy::Copy)),
        Err(error) => return Err(error.into()),
    }
    let cloned = dir.path().join(name);
    fs::set_permissions(&cloned, copy.as_file().metadata()?.permissions())?;
    let file = File::options().read(true).write(true).open(&cloned)?;
    fs::rename(cloned, copy.path())?;
    Ok((
        tempfile::NamedTempFile::from_parts(file, copy.into_temp_path()),
        LinkStrategy::Reflink,
    ))
}

fn can_hardlink(metadata: &Metadata, executable: bool) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().readonly()
            && (metadata.permissions().mode() & 0o111 != 0) == executable
    }
    #[cfg(not(unix))]
    {
        // Windows cannot remove a read-only hardlink with std without changing CAS permissions.
        let _ = (metadata, executable);
        false
    }
}

fn matches(prefix: &Path, file: &InstalledFile) -> Result<Option<bool>, Error> {
    let relative = file_path(&file.path)?;
    let leaf = Leaf::installed(file);
    match inspect(prefix, relative, leaf) {
        Ok(Some(_)) if leaf == Leaf::Symlink => Ok(Some(
            fs::read_link(prefix.join(relative))?
                .to_str()
                .is_some_and(|target| Digest::of(target.as_bytes()) == file.digest),
        )),
        Ok(Some(_)) => Ok(Some(
            Digest::copy(File::open(prefix.join(relative))?, io::sink())? == file.digest,
        )),
        Ok(None) => Ok(None),
        Err(Error::Conflict(_)) => Ok(Some(false)),
        Err(e) => Err(e),
    }
}

pub fn verify(prefix: &Path, cache_root: &Path) -> Result<(), Error> {
    let prefix = validate_prefix(prefix, cache_root)?;
    let mut drift = Vec::new();
    for receipt in receipts(&prefix)?.into_values() {
        for file in receipt.files {
            let path = prefix.join(&file.path);
            if matches(&prefix, &file)? != Some(true)
                || (file.strategy == LinkStrategy::Symlink
                    && !path
                        .canonicalize()
                        .is_ok_and(|target| within(&target, &prefix)))
            {
                drift.push(path);
            }
        }
    }
    if drift.is_empty() {
        Ok(())
    } else {
        Err(Error::Drift(drift))
    }
}

pub fn uninstall(
    prefix: &Path,
    cache_root: &Path,
    package: &PackageName,
) -> Result<Vec<PathBuf>, Error> {
    let prefix = validate_prefix(prefix, cache_root)?;
    let cache_root = resolve(&std::path::absolute(cache_root)?)?;
    if within(&prefix.join(RECEIPTS), &cache_root) {
        return Err(Error::Path(prefix.join(RECEIPTS)));
    }
    let mut modified = Vec::new();
    for mut receipt in receipts(&prefix)?.into_values() {
        if receipt.package.name != *package {
            continue;
        }
        let mut keep = Vec::new();
        for file in receipt.files {
            let path = prefix.join(&file.path);
            let state = if within(&path, &cache_root) {
                Some(false)
            } else {
                matches(&prefix, &file)?
            };
            match state {
                Some(true) => fs::remove_file(path)?,
                None => {}
                Some(false) => {
                    modified.push(path);
                    keep.push(file);
                }
            }
        }
        if keep.is_empty() {
            fs::remove_file(prefix.join(RECEIPTS).join(receipt_name(&receipt.package)))?;
        } else {
            receipt.files = keep;
            write_receipt(&prefix, receipt)?;
        }
    }
    Ok(modified)
}

#[cfg(test)]
mod tests {
    use dorn_core::{SourceId, Version};

    use super::*;

    fn setup() -> (tempfile::TempDir, LocalCas, InstallRequest) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("cache");
        let cas = LocalCas::open(root.join("cas")).unwrap();
        let request = InstallRequest {
            prefix: temp.path().join("prefix"),
            cache_root: root,
            packages: vec![],
            strategies: vec![LinkStrategy::Hardlink],
        };
        (temp, cas, request)
    }

    #[cfg(unix)]
    #[test]
    fn captures_installs_and_verifies_symlinks_without_following_them_on_uninstall() {
        use std::os::unix::fs::symlink;

        let (temp, cas, mut req) = setup();
        let stage = temp.path().join("stage");
        fs::create_dir_all(stage.join("lib/v1")).unwrap();
        fs::write(stage.join("lib/v1/file"), b"payload").unwrap();
        symlink("v1", stage.join("lib/current")).unwrap();
        symlink("current/file", stage.join("lib/library")).unwrap();
        symlink("library", stage.join("lib/link")).unwrap();

        let manifest = ArtifactManifest::capture(&cas, &stage).unwrap();
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.symlinks.len(), 3);
        let digest = manifest.files[0].digest;
        let package = package("links");
        req.packages.push((package.clone(), manifest));
        let first = install(&cas, &req).unwrap();
        assert_eq!(install(&cas, &req).unwrap(), first);
        let link = req.prefix.join("lib/link");
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("library"));
        assert_eq!(fs::read(&link).unwrap(), b"payload");
        verify(&req.prefix, &req.cache_root).unwrap();

        let cache_file = cas.path(&digest);
        fs::remove_file(&link).unwrap();
        symlink(&cache_file, &link).unwrap();
        assert!(matches!(
            verify(&req.prefix, &req.cache_root),
            Err(Error::Drift(_))
        ));
        let modified = uninstall(&req.prefix, &req.cache_root, &package.name).unwrap();
        assert_eq!(
            modified,
            [req.prefix.canonicalize().unwrap().join("lib/link")]
        );
        assert_eq!(fs::read_link(&link).unwrap(), cache_file);
        assert!(fs::symlink_metadata(req.prefix.join("lib/current")).is_err());
        assert!(fs::symlink_metadata(req.prefix.join("lib/library")).is_err());
        assert_eq!(cas.read(&digest).unwrap(), b"payload");
    }

    #[test]
    fn copies_file_and_directory_link_targets_without_symlink_privileges() {
        use dorn_cache::ArtifactSymlink;

        let (_temp, cas, mut req) = setup();
        let original = file(
            &cas,
            "lib/v1/pkgconfig/demo.pc",
            b"prefix=/build/demo\n",
            true,
        );
        let digest = original.digest;
        let package = package("links");
        req.packages.push((
            package.clone(),
            ArtifactManifest {
                files: vec![original],
                directories: vec!["lib/v1/empty".into()],
                relocation_prefixes: vec!["/build/demo".into()],
                symlinks: vec![
                    ArtifactSymlink {
                        path: "lib/current".into(),
                        target: "v1".into(),
                    },
                    ArtifactSymlink {
                        path: "alias".into(),
                        target: "lib/current/pkgconfig/demo.pc".into(),
                    },
                ],
                ..ArtifactManifest::default()
            },
        ));
        #[cfg(windows)]
        let installed = install(&cas, &req).unwrap();
        #[cfg(not(windows))]
        let installed = install_with_link_copies(&cas, &req, true).unwrap();
        assert!(
            installed[0]
                .files
                .iter()
                .all(|file| file.strategy == LinkStrategy::Copy)
        );
        let original = req.prefix.join("lib/v1/pkgconfig/demo.pc");
        let alias = req.prefix.join("alias");
        assert_eq!(fs::read(&alias).unwrap(), fs::read(&original).unwrap());
        assert_ne!(fs::read(&alias).unwrap(), b"prefix=/build/demo\n");
        assert_eq!(
            fs::read(req.prefix.join("lib/current/pkgconfig/demo.pc")).unwrap(),
            fs::read(&original).unwrap()
        );
        assert!(req.prefix.join("lib/current/empty").is_dir());
        assert!(!fs::symlink_metadata(&alias).unwrap().is_symlink());
        verify(&req.prefix, &req.cache_root).unwrap();
        assert!(
            uninstall(&req.prefix, &req.cache_root, &package.name)
                .unwrap()
                .is_empty()
        );
        assert!(!alias.exists());
        assert_eq!(cas.read(&digest).unwrap(), b"prefix=/build/demo\n");
    }

    #[cfg(unix)]
    #[test]
    fn relocates_metadata_backing_files_in_both_link_modes() {
        use std::os::unix::fs::symlink;

        let (temp, cas, mut req) = setup();
        let stage = temp.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let contents = format!("prefix={}\n", stage.canonicalize().unwrap().display());
        fs::write(stage.join("metadata"), &contents).unwrap();
        fs::write(stage.join("other.cmake"), &contents).unwrap();
        symlink("metadata", stage.join("chain")).unwrap();
        symlink("chain", stage.join("demo.pc")).unwrap();
        symlink("other.cmake", stage.join("other")).unwrap();
        let manifest = ArtifactManifest::capture(&cas, &stage).unwrap();
        assert!(manifest.files.iter().all(|file| file.needs_relocation));
        req.packages.push((package("links"), manifest));
        for copy_links in [false, true] {
            req.prefix = temp.path().join(if copy_links { "copy" } else { "link" });
            install_with_link_copies(&cas, &req, copy_links).unwrap();
            let expected = format!("prefix={}\n", req.prefix.canonicalize().unwrap().display());
            for name in ["metadata", "chain", "demo.pc", "other.cmake", "other"] {
                assert_eq!(fs::read_to_string(req.prefix.join(name)).unwrap(), expected);
            }
        }
        assert_eq!(
            cas.read(&Digest::of(contents.as_bytes())).unwrap(),
            contents.as_bytes()
        );
    }

    #[cfg(unix)]
    #[test]
    fn verify_detects_a_dangling_link_to_an_empty_directory() {
        use std::os::unix::fs::symlink;

        let (temp, cas, mut req) = setup();
        let stage = temp.path().join("stage");
        fs::create_dir_all(stage.join("empty")).unwrap();
        symlink("empty", stage.join("alias")).unwrap();
        let manifest = ArtifactManifest::capture(&cas, &stage).unwrap();
        let package = package("links");
        req.packages.push((package.clone(), manifest));
        install(&cas, &req).unwrap();
        verify(&req.prefix, &req.cache_root).unwrap();

        fs::remove_dir(req.prefix.join("empty")).unwrap();
        let alias = req.prefix.canonicalize().unwrap().join("alias");
        assert!(matches!(
            verify(&req.prefix, &req.cache_root),
            Err(Error::Drift(paths)) if paths == [alias.clone()]
        ));
        assert!(
            uninstall(&req.prefix, &req.cache_root, &package.name)
                .unwrap()
                .is_empty()
        );
        assert!(fs::symlink_metadata(alias).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reinstall_replaces_owned_files_and_symlinks_in_both_directions() {
        use dorn_cache::ArtifactSymlink;

        let (_temp, cas, mut req) = setup();
        let original = file(&cas, "alias", b"first", false);
        let target = file(&cas, "target", b"second", false);
        req.packages.push((
            package("demo"),
            ArtifactManifest {
                files: vec![original.clone(), target.clone()],
                ..ArtifactManifest::default()
            },
        ));
        install(&cas, &req).unwrap();

        req.packages[0].1 = ArtifactManifest {
            files: vec![target],
            symlinks: vec![ArtifactSymlink {
                path: "alias".into(),
                target: "target".into(),
            }],
            ..ArtifactManifest::default()
        };
        install(&cas, &req).unwrap();
        let alias = req.prefix.join("alias");
        assert_eq!(fs::read_link(&alias).unwrap(), Path::new("target"));
        verify(&req.prefix, &req.cache_root).unwrap();

        req.packages[0].1.symlinks.clear();
        req.packages[0].1.files.push(original);
        install(&cas, &req).unwrap();
        assert!(!fs::symlink_metadata(&alias).unwrap().is_symlink());
        assert_eq!(fs::read(&alias).unwrap(), b"first");
        assert_eq!(fs::read(req.prefix.join("target")).unwrap(), b"second");
        verify(&req.prefix, &req.cache_root).unwrap();
    }

    fn package(name: &str) -> PackageId {
        PackageId {
            name: name.parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::default_registry(),
        }
    }

    fn file(cas: &LocalCas, path: &str, bytes: &[u8], needs_relocation: bool) -> ArtifactFile {
        ArtifactFile {
            path: path.to_owned(),
            digest: cas.put_bytes(bytes).unwrap(),
            executable: false,
            needs_relocation,
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn reflink_or_copy_verifies_and_keeps_cas_private() {
        let (temp, cas, _) = setup();
        let file = file(&cas, "lib/demo.a", b"original", false);
        let dir = temp.path();
        let manifest = ArtifactManifest::default();
        let (path, installed) = stage(&cas, &manifest, &file, dir, dir, &[], false).unwrap();
        let input = File::open(cas.path(&file.digest)).unwrap();
        #[cfg(any(target_os = "linux", windows))]
        let cloned = tempfile::NamedTempFile::new_in(dir).unwrap();
        #[cfg(target_os = "linux")]
        let supported = rustix::fs::ioctl_ficlone(cloned.as_file(), &input).is_ok();
        #[cfg(windows)]
        let supported = reflink_copy::reflink_file(&input, cloned.as_file()).is_ok();
        #[cfg(any(target_os = "linux", windows))]
        let expected = if supported {
            LinkStrategy::Reflink
        } else {
            LinkStrategy::Copy
        };
        #[cfg(target_os = "macos")]
        let expected = {
            let probe = tempfile::tempdir_in(dir).unwrap();
            let result = rustix::fs::fclonefileat(
                &input,
                File::open(probe.path()).unwrap(),
                "clone",
                rustix::fs::CloneFlags::NOOWNERCOPY,
            );
            if result.is_ok() {
                LinkStrategy::Reflink
            } else {
                LinkStrategy::Copy
            }
        };
        assert_eq!(installed.strategy, expected);
        println!("materialization strategy: {:?}", installed.strategy);
        fs::write(&path, b"modified").unwrap();
        assert_eq!(cas.read(&file.digest).unwrap(), b"original");
        assert!(
            fs::metadata(cas.path(&file.digest))
                .unwrap()
                .permissions()
                .readonly()
        );
        let mut corrupt = file.clone();
        corrupt.digest = Digest::of(b"different");
        let candidate = cas.path(&corrupt.digest);
        fs::create_dir_all(candidate.parent().unwrap()).unwrap();
        fs::write(candidate, b"bad").unwrap();
        let count = fs::read_dir(dir).unwrap().count();
        assert!(matches!(
            stage(&cas, &manifest, &corrupt, dir, dir, &[], false),
            Err(Error::Cas(dorn_cas::Error::Corrupt { .. }))
        ));
        assert_eq!(fs::read_dir(dir).unwrap().count(), count);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unsupported_clone_uses_copy_and_removes_private_directory() {
        let dir = tempfile::tempdir().unwrap();
        let copy = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let (copy, strategy) =
            macos_clone(copy, dir.path(), |_, _| Err(rustix::io::Errno::XDEV)).unwrap();
        assert_eq!(strategy, LinkStrategy::Copy);
        assert_eq!(copy.as_file().metadata().unwrap().len(), 0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn relocates_private_text_and_leaves_modified_files_on_uninstall() {
        let (_temp, cas, mut req) = setup();
        let archive = file(&cas, "lib/libdemo.a", b"demo", false);
        let text = file(&cas, "lib/pkgconfig/demo.pc", b"prefix=/build/demo\n", true);
        let package = package("example/demo");
        req.packages.push((
            package.clone(),
            ArtifactManifest {
                non_hermetic: false,
                relocation_prefixes: vec!["/build/demo".into()],
                files: vec![text.clone(), archive.clone()],
                ..ArtifactManifest::default()
            },
        ));
        let first = install(&cas, &req).unwrap();
        assert_eq!(install(&cas, &req).unwrap(), first);
        let receipt = &first[0];
        assert_eq!(
            receipt.files[0].strategy,
            if cfg!(unix) {
                LinkStrategy::Hardlink
            } else {
                LinkStrategy::Copy
            }
        );
        assert_eq!(receipt.files[1].strategy, LinkStrategy::Copy);
        assert_ne!(receipt.files[1].digest, text.digest);
        let pc = req.prefix.join(&text.path);
        assert!(!fs::read_to_string(&pc).unwrap().contains("/build/demo"));
        assert!(
            req.prefix
                .join(RECEIPTS)
                .join("example__demo-1.0.0.toml")
                .is_file()
        );
        verify(&req.prefix, &req.cache_root).unwrap();
        fs::write(&pc, b"modified").unwrap();
        assert!(matches!(
            verify(&req.prefix, &req.cache_root),
            Err(Error::Drift(_))
        ));
        let canonical_pc = pc.canonicalize().unwrap();
        assert_eq!(
            uninstall(&req.prefix, &req.cache_root, &package.name).unwrap(),
            [canonical_pc]
        );
        assert!(!req.prefix.join(archive.path).exists());
        assert_eq!(fs::read(&pc).unwrap(), b"modified");
        for digest in [archive.digest, text.digest] {
            cas.verify(&digest).unwrap();
            assert!(
                fs::metadata(cas.path(&digest))
                    .unwrap()
                    .permissions()
                    .readonly()
            );
        }
    }

    #[test]
    fn does_nothing_for_empty_requests_and_preflights_unowned_files() {
        let (_temp, cas, mut req) = setup();
        assert!(install(&cas, &req).unwrap().is_empty());
        assert!(!req.prefix.exists());
        verify(&req.prefix, &req.cache_root).unwrap();
        assert!(
            uninstall(&req.prefix, &req.cache_root, &package("demo").name)
                .unwrap()
                .is_empty()
        );
        assert!(validate_prefix(Path::new("relative"), &req.cache_root).is_err());
        assert!(validate_prefix(&req.cache_root.join("child"), &req.cache_root).is_err());

        fs::create_dir(&req.prefix).unwrap();
        let occupied = req.prefix.join("existing");
        fs::write(&occupied, b"user owned").unwrap();
        req.packages.push((
            package("demo"),
            ArtifactManifest {
                files: vec![
                    file(&cas, "new", b"new", false),
                    file(&cas, "existing", b"existing", false),
                ],
                ..ArtifactManifest::default()
            },
        ));
        let err = install(&cas, &req).unwrap_err();
        assert!(
            matches!(err, Error::Conflict(paths) if paths == [occupied.canonicalize().unwrap()])
        );
        assert_eq!(fs::read(&occupied).unwrap(), b"user owned");
        assert!(!req.prefix.join("new").exists());
    }

    #[test]
    fn corrupt_source_is_not_published() {
        let (_temp, cas, mut req) = setup();
        let file = file(&cas, "artifact", b"original", false);
        let fake_path = cas.path(&file.digest);
        let mut permissions = fs::metadata(&fake_path).unwrap().permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o600);
        }
        #[cfg(not(unix))]
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "The test must write to the CAS blob on platforms without Unix mode bits"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&fake_path, permissions).unwrap();
        fs::write(&fake_path, b"corrupt").unwrap();
        req.strategies = vec![LinkStrategy::Copy];
        req.packages.push((
            package("demo"),
            ArtifactManifest {
                files: vec![file],
                ..ArtifactManifest::default()
            },
        ));
        assert!(matches!(
            install(&cas, &req),
            Err(Error::Cas(dorn_cas::Error::Corrupt { .. }))
        ));
        assert!(!req.prefix.join("artifact").exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_into_the_cache() {
        let (temp, cas, mut req) = setup();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&req.cache_root, &alias).unwrap();
        assert!(validate_prefix(&alias.join("subdir"), &req.cache_root).is_err());
        fs::create_dir(&req.prefix).unwrap();
        std::os::unix::fs::symlink(cas.root(), req.prefix.join("lib")).unwrap();
        req.packages.push((
            package("demo"),
            ArtifactManifest {
                files: vec![file(&cas, "lib/extra", b"not permitted", false)],
                ..ArtifactManifest::default()
            },
        ));
        assert!(matches!(install(&cas, &req), Err(Error::Conflict(_))));
        assert!(!cas.root().join("extra").exists());
    }
}
