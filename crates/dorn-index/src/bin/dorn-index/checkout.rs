use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use dorn_core::{Digest, PackageName};
use dorn_index::{
    INDEX_PATH, MANIFEST_PATH, Manifest, PACKAGE_INDEX_DIR, PackageIndex, package_index_path,
    release_dir, verify_blob,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn at<T, E: std::fmt::Display>(path: &Path, result: std::result::Result<T, E>) -> Result<T> {
    result.map_err(|err| format!("{}: {err}", path.display()).into())
}

pub fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|part| !part.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => at(path, Err(err)),
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let meta = at(path, fs::symlink_metadata(path))?;
    if !meta.is_file() {
        return Err(format!("{}: expected a regular file", path.display()).into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return Err(format!("{}: file must not be executable", path.display()).into());
        }
    }
    at(path, fs::read(path))
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    if metadata(path)?.is_some() && read(path)? == bytes {
        return Ok(());
    }
    at(path, fs::create_dir_all(parent(path)))?;
    let mut file = at(path, tempfile::NamedTempFile::new_in(parent(path)))?;
    at(path, file.write_all(bytes))?;
    at(path, file.persist(path))?;
    Ok(())
}

fn files(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut files = BTreeSet::new();
    if metadata(root)?.is_some() {
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            if !at(&dir, fs::symlink_metadata(&dir))?.is_dir() {
                return Err(format!("{}: expected a real directory", dir.display()).into());
            }
            for entry in at(&dir, fs::read_dir(&dir))? {
                let entry = at(&dir, entry)?;
                let path = entry.path();
                let kind = at(&path, entry.file_type())?;
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() {
                    files.insert(path);
                } else {
                    return Err(format!(
                        "{}: expected a regular file or directory",
                        path.display()
                    )
                    .into());
                }
            }
        }
    }
    Ok(files)
}

fn read_sidecar(
    path: &Path,
    author_files: &BTreeSet<PathBuf>,
    sidecars: &mut BTreeSet<PathBuf>,
) -> Result<Vec<u8>> {
    if !author_files.contains(path) {
        return Err(format!(
            "{}: missing sidecar with exact path spelling",
            path.display()
        )
        .into());
    }
    sidecars.insert(path.to_owned());
    read(path)
}

pub struct Checkout {
    root: PathBuf,
    shards: BTreeMap<PackageName, Vec<u8>>,
    generated: BTreeSet<PathBuf>,
}

impl Checkout {
    pub fn load(root: &Path) -> Result<Self> {
        let root = at(root, root.canonicalize())?;
        if !root.is_dir() {
            return Err(format!("{}: expected a directory", root.display()).into());
        }
        let author_files = files(&root.join("packages"))?;
        let mut shards = BTreeMap::new();
        let mut sidecars = BTreeSet::new();
        for path in &author_files {
            if path.file_name().is_none_or(|name| name != "index.json") {
                continue;
            }
            let bytes = read(path)?;
            let shard = at(path, PackageIndex::parse(&bytes))?;
            if *path
                != root
                    .join("packages")
                    .join(shard.name.to_string())
                    .join("index.json")
            {
                return Err(format!(
                    "{}: misplaced package input for {}",
                    path.display(),
                    shard.name
                )
                .into());
            }
            for release in shard.versions {
                let dir = root.join(release_dir(&shard.name, &release.version));
                if release.build.recipe.is_some() {
                    let path = dir.join("recipe.toml");
                    let bytes = read_sidecar(&path, &author_files, &mut sidecars)?;
                    at(&path, release.verify_recipe(&shard.name, &bytes))?;
                }
                for (i, digest) in release.build.patches.iter().enumerate() {
                    let path = dir.join(format!("patches/{:04}.patch", i + 1));
                    let bytes = read_sidecar(&path, &author_files, &mut sidecars)?;
                    at(&path, verify_blob(&bytes, digest))?;
                }
            }
            shards.insert(shard.name, bytes);
        }
        for path in author_files.difference(&sidecars) {
            if path.ends_with("recipe.toml")
                || (parent(path).ends_with("patches")
                    && path.extension().is_some_and(|ext| ext == "patch"))
            {
                return Err(format!(
                    "{}: sidecar is not listed in a package input",
                    path.display()
                )
                .into());
            }
        }
        let index = root.join(INDEX_PATH);
        let index_parent = parent(&index);
        if metadata(index_parent)?.is_some_and(|meta| !meta.is_dir()) {
            return Err(format!("{}: expected a real directory", index_parent.display()).into());
        }
        let generated = files(&index)?;
        Ok(Self {
            root,
            shards,
            generated,
        })
    }

    fn expected(&self, manifest: &mut Manifest) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
        let mut files = BTreeMap::new();
        manifest.packages.clear();
        for (name, bytes) in &self.shards {
            manifest.packages.insert(name.clone(), Digest::of(bytes));
            files.insert(self.root.join(package_index_path(name)), bytes.clone());
        }
        let path = self.root.join(MANIFEST_PATH);
        files.insert(path.clone(), at(&path, manifest.canonical_bytes())?);
        Ok(files)
    }

    fn manifest(&self) -> Result<Manifest> {
        let path = self.root.join(MANIFEST_PATH);
        at(&path, Manifest::parse(&read(&path)?))
    }

    fn extras<'a>(
        &'a self,
        expected: &'a BTreeMap<PathBuf, Vec<u8>>,
    ) -> impl Iterator<Item = &'a PathBuf> {
        self.generated
            .iter()
            .filter(move |path| !expected.contains_key(*path))
    }

    pub fn check_previous(&self, previous_root: &Path) -> Result<()> {
        for path in files(&previous_root.join(PACKAGE_INDEX_DIR))? {
            let bytes = read(&path)?;
            let old = at(&path, PackageIndex::parse(&bytes))?;
            if path != previous_root.join(package_index_path(&old.name)) {
                return Err(format!(
                    "{}: misplaced published shard for {}",
                    path.display(),
                    old.name
                )
                .into());
            }
            let Some(current) = self.shards.get(&old.name) else {
                return Err(format!(
                    "{}: published package {} was removed",
                    path.display(),
                    old.name
                )
                .into());
            };
            if *current == bytes {
                continue;
            }
            let new = at(&path, PackageIndex::parse(current))?;
            let versions = new
                .versions
                .into_iter()
                .map(|release| (release.version.clone(), release))
                .collect::<BTreeMap<_, _>>();
            for mut release in old.versions {
                let Some(new) = versions.get(&release.version) else {
                    return Err(format!(
                        "{}: published version {} was removed",
                        path.display(),
                        release.version
                    )
                    .into());
                };
                release.yanked = new.yanked;
                if release != *new {
                    return Err(format!(
                        "{}: published version {} is immutable except for yanked",
                        path.display(),
                        release.version
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    pub fn build(&self, mut manifest: Manifest, previous: Option<&Path>) -> Result<()> {
        let path = self.root.join(MANIFEST_PATH);
        let expected = self.expected(&mut manifest)?;
        if self.generated.contains(&path) {
            let current = self.manifest()?;
            if current.registry != manifest.registry {
                return Err(format!(
                    "{}: a changed snapshot requires the same registry identity",
                    path.display()
                )
                .into());
            }
            if current != manifest {
                for (name, digest) in current.packages {
                    if manifest.packages.get(&name) != Some(&digest) {
                        let path = self.root.join(package_index_path(&name));
                        if !manifest.packages.contains_key(&name) {
                            return Err(format!(
                                "{}: published package {name} was removed",
                                path.display()
                            )
                            .into());
                        }
                        at(&path, verify_blob(&read(&path)?, &digest))?;
                    }
                }
                self.check_previous(&self.root)?;
            }
        }
        if let Some(previous) = previous {
            self.check_previous(previous)?;
        }
        if let Some(extra) = self.extras(&expected).next() {
            return Err(format!(
                "{}: extra generated file; remove it explicitly before rebuilding",
                extra.display()
            )
            .into());
        }
        for (path, bytes) in expected {
            write(&path, &bytes)?;
        }
        Ok(())
    }

    pub fn check(&self) -> Result<Manifest> {
        let manifest = self.manifest()?;
        let expected = self.expected(&mut manifest.clone())?;
        if let Some(extra) = self.extras(&expected).next() {
            return Err(format!("{}: extra generated file", extra.display()).into());
        }
        for (path, bytes) in expected {
            if read(&path)? != bytes {
                return Err(format!("{}: stale or tampered generated file", path.display()).into());
            }
        }
        Ok(manifest)
    }
}
