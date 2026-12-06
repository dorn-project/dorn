use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use dorn_abi::{AbiProfile, CRuntime};
use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageKey, SourceId, Version};
use serde::{Deserialize, Serialize};

use crate::{
    ArtifactFile, ArtifactManifest, ArtifactSymlink, BinaryCache, BuildKey, BuildKeyInput, Error,
    tree::CapturedTree,
};

const SCHEMA: u32 = 1;
const INDEX_DIR: &str = "index-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document {
    schema: u32,
    non_hermetic: bool,
    #[serde(default)]
    relocation_prefixes: Vec<String>,
    pub files: Vec<ArtifactFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    symlinks: Vec<ArtifactSymlink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    directories: Vec<String>,
}

pub struct LocalBinaryCache<'a> {
    pub root: PathBuf,
    pub cas: &'a LocalCas,
}

impl LocalBinaryCache<'_> {
    pub fn mark(&self, marked: &mut BTreeSet<Digest>) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct References {
            files: Vec<ArtifactFile>,
        }
        let shards = match fs::read_dir(self.root.join(INDEX_DIR)) {
            Ok(shards) => shards,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for shard in shards {
            let shard = shard?;
            let name = shard.file_name();
            let Some(prefix) = name.to_str().filter(|name| name.len() == 2) else {
                continue;
            };
            if !shard.file_type()?.is_dir() {
                continue;
            }
            for entry in fs::read_dir(shard.path())? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(suffix) = name.to_str().filter(|name| name.len() == 62) else {
                    continue;
                };
                if format!("blake3:{prefix}{suffix}")
                    .parse::<Digest>()
                    .is_err()
                    || !entry.file_type()?.is_file()
                {
                    continue;
                }
                let digest = fs::read_to_string(entry.path())?.trim().parse()?;
                marked.insert(digest);
                let bytes = match self.cas.read(&digest) {
                    Ok(bytes) => bytes,
                    Err(dorn_cas::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                let references: References =
                    toml::from_str(std::str::from_utf8(&bytes).map_err(io::Error::other)?)?;
                marked.extend(references.files.into_iter().map(|file| file.digest));
            }
        }
        Ok(())
    }

    pub(super) fn index_path(&self, key: &BuildKey) -> PathBuf {
        let hex = key.0.hex();
        let (shard, name) = hex.split_at(2);
        self.root.join(INDEX_DIR).join(shard).join(name)
    }

    fn candidates(&self, input: &BuildKeyInput) -> PathBuf {
        let mut group = input.clone();
        group.abi_fingerprint = Digest::of(b"abi-candidate-group-v1");
        self.root
            .join("abi-v1")
            .join(BuildKey::compute(&group).hex())
    }

    pub fn record_abi(&self, input: &BuildKeyInput, abi: &AbiProfile) -> Result<(), Error> {
        let key = BuildKey::compute(input).hex();
        let dir = self.candidates(input);
        fs::create_dir_all(&dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        temp.write_all(toml::to_string(abi)?.as_bytes())?;
        temp.persist(dir.join(&key)).map_err(|err| err.error)?;
        let dir = self.root.join("versions-v1");
        fs::create_dir_all(&dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        temp.write_all(toml::to_string(&input.package)?.as_bytes())?;
        temp.persist(dir.join(key)).map_err(|err| err.error)?;
        Ok(())
    }

    pub fn cached_versions(&self) -> Result<BTreeMap<PackageKey, BTreeSet<Version>>, Error> {
        let mut versions = BTreeMap::<_, BTreeSet<_>>::new();
        let entries = match fs::read_dir(self.root.join("versions-v1")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(versions),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            let Some(key) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok())
            else {
                continue;
            };
            if entry.file_type()?.is_file() && self.lookup(&key)?.is_some() {
                let package: PackageId = toml::from_str(&fs::read_to_string(entry.path())?)?;
                versions
                    .entry(package.key())
                    .or_default()
                    .insert(package.version);
            }
        }
        Ok(versions)
    }

    pub(super) fn publish(&self, key: &BuildKey, digest: Digest) -> Result<(), Error> {
        let path = self.index_path(key);
        let dir = path
            .parent()
            .ok_or_else(|| Error::ArtifactPath(path.clone()))?;
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(temp, "{digest}")?;
        match temp.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                let existing = fs::read_to_string(&path)?.trim().parse()?;
                if existing == digest {
                    Ok(())
                } else {
                    Err(Error::Conflict {
                        key: key.0,
                        existing,
                        new: digest,
                    })
                }
            }
            Err(error) => Err(error.error.into()),
        }
    }
}

impl BinaryCache for LocalBinaryCache<'_> {
    fn lookup(&self, key: &BuildKey) -> Result<Option<ArtifactManifest>, Error> {
        let digest: Digest = match fs::read_to_string(self.index_path(key)) {
            Ok(text) => text.trim().parse()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let bytes = match self.cas.read(&digest) {
            Ok(bytes) => bytes,
            Err(dorn_cas::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let manifest = decode(&bytes)?;
        for file in &manifest.files {
            match fs::metadata(self.cas.path(&file.digest)) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some(manifest))
    }

    fn compatible_key(
        &self,
        input: &BuildKeyInput,
        abi: &AbiProfile,
        c_only: bool,
    ) -> Result<Option<BuildKey>, Error> {
        let entries = match fs::read_dir(self.candidates(input)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut best = None;
        let mut candidate = input.clone();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(indexed_key) = name.to_str().and_then(|name| name.parse::<BuildKey>().ok())
            else {
                continue;
            };
            if !entry.file_type()?.is_file() {
                continue;
            }
            let provided: AbiProfile = toml::from_str(&fs::read_to_string(entry.path())?)?;
            if !abi.compatible_for_language(&provided, c_only) {
                continue;
            }
            candidate.abi_fingerprint = provided.fingerprint();
            let key = BuildKey::compute(&candidate);
            let min = match provided.c_runtime {
                CRuntime::Darwin { min_os } => Some(min_os),
                _ => None,
            };
            let rank = (min, std::cmp::Reverse(key));
            if indexed_key == key
                && best.as_ref().is_none_or(|best| rank > *best)
                && self.lookup(&key)?.is_some()
            {
                best = Some(rank);
            }
        }
        Ok(best.map(|(_, std::cmp::Reverse(key))| key))
    }

    fn store(&self, key: &BuildKey, manifest: &ArtifactManifest) -> Result<(), Error> {
        let mut manifest = manifest.clone();
        canonicalize(&mut manifest)?;
        let text = toml::to_string(&Document {
            schema: SCHEMA,
            non_hermetic: manifest.non_hermetic,
            relocation_prefixes: manifest.relocation_prefixes,
            files: manifest.files,
            symlinks: manifest.symlinks,
            directories: manifest.directories,
        })?;
        let digest = Digest::of(text.as_bytes());
        self.cas.put_reader_expect(text.as_bytes(), &digest)?;
        self.cas.verify(&digest)?;
        self.publish(key, digest)
    }
}

pub(super) fn decode(bytes: &[u8]) -> Result<ArtifactManifest, Error> {
    let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    let Document {
        schema,
        non_hermetic,
        relocation_prefixes,
        files,
        symlinks,
        directories,
    } = toml::from_str(text)?;
    if schema != SCHEMA {
        return Err(Error::Schema(schema));
    }
    let mut manifest = ArtifactManifest {
        non_hermetic,
        relocation_prefixes,
        files,
        symlinks,
        directories,
    };
    canonicalize(&mut manifest)?;
    Ok(manifest)
}

impl ArtifactManifest {
    /// Rewrite staging paths in verified text metadata for a private destination prefix.
    pub fn relocate_text(&self, mut text: &str, prefix: &Path) -> Option<String> {
        let dest = prefix.to_str()?;
        let dest = if cfg!(windows) {
            dest.strip_prefix(r"\\?\UNC\")
                .map(|tail| format!("//{tail}"))
                .unwrap_or_else(|| dest.trim_start_matches(r"\\?\").to_owned())
                .replace('\\', "/")
        } else {
            dest.to_owned()
        };
        let mut relocated = String::new();
        let mut found = false;
        while let Some((offset, old)) = self
            .relocation_prefixes
            .iter()
            .filter(|old| !old.is_empty())
            .filter_map(|old| text.find(old).map(|offset| (offset, old)))
            .min_by_key(|(offset, old)| (*offset, std::cmp::Reverse(old.len())))
        {
            found = true;
            relocated.push_str(&text[..offset]);
            relocated.push_str(&dest);
            text = &text[offset + old.len()..];
        }
        relocated.push_str(text);
        found.then_some(relocated)
    }

    /// Capture regular files as blobs and in-tree symlinks as metadata.
    pub fn capture(cas: &LocalCas, dir: &Path) -> Result<Self, Error> {
        if !fs::symlink_metadata(dir)?.is_dir() {
            return Err(Error::ArtifactPath(dir.into()));
        }
        let root = dir.canonicalize()?;
        let tree = CapturedTree::read(&root)?;
        let text_metadata = tree.tree()?.text_metadata();
        let absolute = std::path::absolute(dir)?;
        let mut prefixes = Vec::new();
        for path in [&root, &absolute] {
            let prefix = path
                .to_str()
                .ok_or_else(|| Error::ArtifactPath(path.clone()))?;
            prefixes.push(prefix.to_owned());
            if cfg!(windows) {
                let normal = if let Some(unc) = prefix.strip_prefix(r"\\?\UNC\") {
                    format!(r"\\{unc}")
                } else {
                    prefix.strip_prefix(r"\\?\").unwrap_or(prefix).to_owned()
                };
                prefixes.push(normal.replace('\\', "/"));
                prefixes.push(normal);
            }
        }
        let mut files = Vec::new();
        let mut includes_prefix = false;
        for (relative, metadata) in &tree.files {
            let path = root.join(relative);
            let digest = cas.put_reader(File::open(&path)?)?;
            cas.verify(&digest)?;
            let has_prefix = text_metadata.contains(relative.as_str())
                && contains_prefix(&cas.path(&digest), &prefixes)?;
            includes_prefix |= has_prefix;
            files.push(ArtifactFile {
                path: relative.clone(),
                digest,
                executable: executable(&path, metadata),
                needs_relocation: has_prefix || binary(&cas.path(&digest))?,
            });
        }
        prefixes.sort_unstable_by_key(|prefix| (std::cmp::Reverse(prefix.len()), prefix.clone()));
        prefixes.dedup();
        let mut manifest = Self {
            non_hermetic: false,
            relocation_prefixes: if includes_prefix {
                prefixes
            } else {
                Vec::new()
            },
            files,
            symlinks: tree.symlinks,
            directories: tree.directories,
        };
        sort_entries(&mut manifest);
        Ok(manifest)
    }
}

fn canonicalize(manifest: &mut ArtifactManifest) -> Result<(), Error> {
    sort_entries(manifest);
    manifest.validate()
}

fn sort_entries(manifest: &mut ArtifactManifest) {
    manifest.files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    manifest
        .symlinks
        .sort_unstable_by(|a, b| a.path.cmp(&b.path));
    manifest.directories.sort_unstable();
}

pub fn validate_path(path: &str) -> Result<(), Error> {
    if path == "."
        || SourceId::path(path).is_err()
        || path.split('/').any(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_lowercase();
            part.contains(['<', '>', '"', '|', '?', '*'])
                || part.ends_with(['.', ' '])
                || matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
                || ["com", "lpt"].iter().any(|prefix| {
                    stem.strip_prefix(prefix).is_some_and(|number| {
                        matches!(
                            number,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    })
                })
        })
    {
        return Err(Error::ArtifactPath(path.into()));
    }
    Ok(())
}

#[cfg(not(unix))]
fn extension(path: &Path) -> Option<String> {
    path.extension()?.to_str().map(str::to_ascii_lowercase)
}

#[cfg(unix)]
fn executable(_: &Path, metadata: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(path: &Path, _: &Metadata) -> bool {
    matches!(
        extension(path).as_deref(),
        Some("exe" | "dll" | "bat" | "cmd")
    )
}

fn contains_prefix(path: &Path, prefixes: &[String]) -> io::Result<bool> {
    let bytes = fs::read(path)?;
    Ok(prefixes.iter().any(|prefix| {
        bytes
            .windows(prefix.len())
            .any(|window| window == prefix.as_bytes())
    }))
}

fn binary(path: &Path) -> io::Result<bool> {
    let mut header = Vec::new();
    File::open(path)?.take(4).read_to_end(&mut header)?;
    if header == b"\x7fELF" {
        let bytes = fs::read(path)?;
        return Ok(!origin_runpath(&bytes));
    }
    if matches!(
        header.as_slice(),
        b"\xfe\xed\xfa\xce"
            | b"\xce\xfa\xed\xfe"
            | b"\xfe\xed\xfa\xcf"
            | b"\xcf\xfa\xed\xfe"
            | b"\xca\xfe\xba\xbe"
            | b"\xbe\xba\xfe\xca"
            | b"\xca\xfe\xba\xbf"
            | b"\xbf\xba\xfe\xca"
    ) {
        return Ok(!relocatable_mach(&fs::read(path)?));
    }
    Ok(header.starts_with(b"MZ"))
}

fn relocatable_mach(bytes: &[u8]) -> bool {
    use goblin::mach::{Mach, SingleArch};

    match Mach::parse(bytes) {
        Ok(Mach::Binary(image)) => relocatable_mach_image(&image, bytes),
        Ok(Mach::Fat(fat)) => {
            fat.narches != 0
                && fat.iter_arches().enumerate().all(|(index, arch)| {
                    let Ok(arch) = arch else { return false };
                    match fat.get(index) {
                        Ok(SingleArch::MachO(image)) => {
                            relocatable_mach_image(&image, arch.slice(bytes))
                        }
                        _ => false,
                    }
                })
        }
        Err(_) => false,
    }
}

fn relocatable_mach_image(image: &goblin::mach::MachO<'_>, bytes: &[u8]) -> bool {
    use goblin::mach::{header::*, load_command::CommandVariant::*};

    let mut next: usize = if image.is_64 { 32 } else { 28 };
    let Some(end) = next.checked_add(image.header.sizeofcmds as usize) else {
        return false;
    };
    if !matches!(image.header.filetype, MH_EXECUTE | MH_DYLIB | MH_BUNDLE) || end > bytes.len() {
        return false;
    }
    image.load_commands.iter().all(|load| {
        let size = load.command.cmdsize();
        if load.offset != next || size < 8 || size > end - next {
            return false;
        }
        next += size;
        let (offset, minimum, allow_system) = match &load.command {
            IdDylib(cmd) => (cmd.dylib.name, 24, false),
            LoadDylib(cmd) | LoadWeakDylib(cmd) | ReexportDylib(cmd) | LoadUpwardDylib(cmd)
            | LazyLoadDylib(cmd) => (cmd.dylib.name, 24, true),
            PreboundDylib(cmd) => (cmd.name, 20, true),
            LoadDylinker(cmd) | IdDylinker(cmd) => (cmd.name, 12, true),
            Rpath(cmd) => (cmd.path, 12, false),
            DyldEnvironment(_) | LoadFvmlib(_) | IdFvmlib(_) | Fvmfile(_) => return false,
            _ => return true,
        };
        let offset = offset as usize;
        if !(minimum..size).contains(&offset) {
            return false;
        }
        let name = &bytes[load.offset + offset..next];
        let Some(length) = name.iter().position(|&byte| byte == 0) else {
            return false;
        };
        let Ok(name) = std::str::from_utf8(&name[..length]) else {
            return false;
        };
        ["@rpath/", "@loader_path/", "@executable_path/"]
            .iter()
            .any(|prefix| {
                name.strip_prefix(prefix)
                    .is_some_and(|relative| !relative.is_empty())
            })
            || (allow_system
                && (name.starts_with("/usr/lib/") || name.starts_with("/System/Library/"))
                && !name.split('/').any(|component| component == ".."))
    }) && next == end
}

fn origin_runpath(bytes: &[u8]) -> bool {
    let Ok(elf) = goblin::elf::Elf::parse(bytes) else {
        return false;
    };
    let Some(dynamic) = elf.dynamic else {
        return false;
    };
    let runpaths = dynamic
        .dyns
        .iter()
        .filter(|entry| entry.d_tag == goblin::elf::dynamic::DT_RUNPATH);
    let mut count = 0;
    for entry in runpaths {
        let Some(path) = usize::try_from(entry.d_val)
            .ok()
            .and_then(|index| elf.dynstrtab.get_at(index))
        else {
            return false;
        };
        if !path.split(':').all(|part| {
            part == "$ORIGIN"
                || part == "${ORIGIN}"
                || part
                    .strip_prefix("$ORIGIN/")
                    .or_else(|| part.strip_prefix("${ORIGIN}/"))
                    .is_some_and(|relative| !relative.is_empty() && !relative.contains('$'))
        }) {
            return false;
        }
        count += 1;
    }
    count == 1 && elf.libraries.iter().all(|name| !name.contains('/'))
}
