use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use boba_cas::LocalCas;
use boba_core::{Digest, SourceId};
use serde::{Deserialize, Serialize};

use crate::{ArtifactFile, ArtifactManifest, BinaryCache, BuildKey, Error};

const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: u32,
    files: Vec<ArtifactFile>,
}

pub struct LocalBinaryCache<'a> {
    pub root: PathBuf,
    pub cas: &'a LocalCas,
}

impl LocalBinaryCache<'_> {
    fn index_path(&self, key: &BuildKey) -> PathBuf {
        let hex = key.0.hex();
        let (shard, name) = hex.split_at(2);
        self.root.join("index").join(shard).join(name)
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
            Err(boba_cas::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
        let Document { schema, mut files } = toml::from_str(text)?;
        if schema != SCHEMA {
            return Err(Error::Schema(schema));
        }
        canonicalize(&mut files)?;
        for file in &files {
            match fs::metadata(self.cas.path(&file.digest)) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some(ArtifactManifest { files }))
    }

    fn store(&self, key: &BuildKey, manifest: &ArtifactManifest) -> Result<(), Error> {
        let mut files = manifest.files.clone();
        canonicalize(&mut files)?;
        let text = toml::to_string(&Document {
            schema: SCHEMA,
            files,
        })?;
        let digest = Digest::of(text.as_bytes());
        self.cas.put_reader_expect(text.as_bytes(), &digest)?;
        self.cas.verify(&digest)?;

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

impl ArtifactManifest {
    /// Capture a staging tree. V1 accepts regular files and directories, not symlinks.
    pub fn capture(cas: &LocalCas, dir: &Path) -> Result<Self, Error> {
        if !fs::symlink_metadata(dir)?.is_dir() {
            return Err(Error::ArtifactPath(dir.into()));
        }
        let root = dir.canonicalize()?;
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
        let mut dirs = vec![(root.clone(), String::new())];
        while let Some((dir, relative)) = dirs.pop() {
            let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(fs::DirEntry::file_name);
            for entry in entries {
                let path = entry.path();
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .ok_or_else(|| Error::ArtifactPath(path.clone()))?;
                let relative = if relative.is_empty() {
                    name.into()
                } else {
                    format!("{relative}/{name}")
                };
                validate_path(&relative)?;
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.is_dir() {
                    dirs.push((path, relative));
                    continue;
                }
                if !metadata.is_file() {
                    return Err(Error::ArtifactPath(path));
                }
                let digest = cas.put_reader(File::open(&path)?)?;
                cas.verify(&digest)?;
                files.push(ArtifactFile {
                    path: relative,
                    digest,
                    executable: executable(&path, &metadata),
                    needs_relocation: needs_relocation(
                        &cas.path(&digest),
                        extension(&path).as_deref(),
                        &prefixes,
                    )?,
                });
            }
        }
        canonicalize(&mut files)?;
        Ok(Self { files })
    }
}

fn canonicalize(files: &mut [ArtifactFile]) -> Result<(), Error> {
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut seen = std::collections::BTreeMap::new();
    for file in files {
        validate_path(&file.path)?;
        for (part, directory) in file
            .path
            .match_indices('/')
            .map(|(index, _)| (&file.path[..index], true))
            .chain([(file.path.as_str(), false)])
        {
            let prior = seen.insert(part.to_lowercase(), (part, directory));
            if prior.is_some_and(|prior| !directory || prior != (part, true)) {
                return Err(Error::ArtifactPath((&file.path).into()));
            }
        }
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), Error> {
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

fn needs_relocation(path: &Path, extension: Option<&str>, prefixes: &[String]) -> io::Result<bool> {
    if matches!(extension, Some("pc" | "cmake")) {
        let bytes = fs::read(path)?;
        if prefixes.iter().any(|prefix| {
            bytes
                .windows(prefix.len())
                .any(|window| window == prefix.as_bytes())
        }) {
            return Ok(true);
        }
    }
    let mut header = Vec::new();
    File::open(path)?.take(4).read_to_end(&mut header)?;
    Ok(header.starts_with(b"MZ")
        || matches!(
            header.as_slice(),
            b"\x7fELF"
                | b"\xfe\xed\xfa\xce"
                | b"\xce\xfa\xed\xfe"
                | b"\xfe\xed\xfa\xcf"
                | b"\xcf\xfa\xed\xfe"
                | b"\xca\xfe\xba\xbe"
                | b"\xbe\xba\xfe\xca"
                | b"\xca\xfe\xba\xbf"
                | b"\xbf\xba\xfe\xca"
        ))
}
