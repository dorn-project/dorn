use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use dorn_core::{Digest, PackageName};
use dorn_index::{
    INDEX_PATH, MANIFEST_PATH, Manifest, PackageIndex, SIGNATURES_PATH, package_index_path,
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
        signatures: &'a Path,
    ) -> impl Iterator<Item = &'a PathBuf> {
        self.generated
            .iter()
            .filter(move |path| *path != signatures && !expected.contains_key(*path))
    }

    pub fn check_previous(&self, previous_root: &Path, manifest: &Manifest) -> Result<()> {
        let path = previous_root.join(MANIFEST_PATH);
        let previous = at(&path, Manifest::parse(&read(&path)?))?;
        if *manifest == previous {
            return Ok(());
        }
        if manifest.registry != previous.registry || manifest.sequence <= previous.sequence {
            return Err(format!(
                "{}: a changed snapshot requires the same registry identity and a higher sequence",
                path.display()
            )
            .into());
        }
        for (name, digest) in &previous.packages {
            let path = previous_root.join(package_index_path(name));
            let Some(current) = manifest.packages.get(name) else {
                return Err(
                    format!("{}: published package {name} was removed", path.display()).into(),
                );
            };
            if current == digest {
                continue;
            }
            let old = at(&path, previous.verify_package(name, &read(&path)?))?;
            let new = at(&path, PackageIndex::parse(&self.shards[name]))?;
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
        let signatures = self.root.join(SIGNATURES_PATH);
        let expected = self.expected(&mut manifest)?;
        let changed = if self.generated.contains(&path) {
            self.check_previous(&self.root, &manifest)?;
            read(&path)? != expected[&path]
        } else {
            true
        };
        if let Some(previous) = previous {
            self.check_previous(previous, &manifest)?;
        }
        if let Some(extra) = self.extras(&expected, &signatures).next() {
            return Err(format!(
                "{}: extra generated file; remove it explicitly before rebuilding",
                extra.display()
            )
            .into());
        }
        if changed && self.generated.contains(&signatures) {
            at(&signatures, fs::remove_file(&signatures))?;
        }
        for (path, bytes) in expected {
            write(&path, &bytes)?;
        }
        Ok(())
    }

    pub fn check(&self) -> Result<Manifest> {
        let manifest = self.manifest()?;
        let expected = self.expected(&mut manifest.clone())?;
        let signatures = self.root.join(SIGNATURES_PATH);
        if let Some(extra) = self.extras(&expected, &signatures).next() {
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
