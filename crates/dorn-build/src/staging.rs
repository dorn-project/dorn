//! Extracts verified source archives into private staging trees before publication.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, UNIX_EPOCH},
};

use bzip2::read::MultiBzDecoder;
use dorn_cas::LocalCas;
use dorn_core::{Digest, MAX_EXPANDED_SOURCE_BYTES as MAX_EXPANDED_BYTES, SourceId};
use flate2::read::MultiGzDecoder;
use liblzma::{
    read::XzDecoder,
    stream::{CONCATENATED, Stream},
};
use zip::ZipArchive;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("source staging I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid ZIP archive: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Cas(#[from] dorn_cas::Error),
    #[error("expected a gzip, xz, bzip2 or zstd-compressed tar or ZIP archive")]
    UnsupportedArchive,
    #[error("source archive exceeds the {0}-byte expanded size limit")]
    ExpandedSize(u64),
    #[error("staging destination already exists: {0:?}")]
    DestinationExists(PathBuf),
    #[error("invalid, duplicate, or unsupported archive entry: {0:?}")]
    Entry(String),
    #[error("could not create source symlink {0:?}: {1}")]
    Symlink(String, #[source] io::Error),
    #[error("ZIP central directory contains duplicate entries")]
    DuplicateZipEntry,
    #[error("strip-components = {0} needs a single directory at each stripped level")]
    Strip(u32),
    #[error("patch {0} does not apply: {1}")]
    Patch(usize, String),
    #[error("build source_subdir {0:?} must name a directory inside the staged source tree")]
    SourceSubdir(String),
}

/// Verified Git registry sidecars applied to a release's staged source tree.
#[derive(Clone, Debug, Default)]
pub struct SourceSidecars {
    pub strip_components: u32,
    pub source_subdir: Option<String>,
    /// Trusted recipe text that replaces any `recipe.toml` shipped in the archive.
    pub recipe: Option<String>,
    /// `-p1` patches applied in order.
    pub patches: Vec<Vec<u8>>,
}

/// Stage a verified archive. Strip a single enclosing directory, if present.
/// The destination's parent must exist and the destination must not exist.
pub fn stage_source(
    cas: &LocalCas,
    archive_digest: &Digest,
    dest_dir: &Path,
) -> Result<PathBuf, Error> {
    stage_source_with(cas, archive_digest, dest_dir, None)
}

/// Like [`stage_source`], but strips exactly the sidecars' leading directories and applies
/// their patches before publication. Returns the build directory inside the published source tree.
pub fn stage_source_with(
    cas: &LocalCas,
    archive_digest: &Digest,
    dest_dir: &Path,
    sidecars: Option<&SourceSidecars>,
) -> Result<PathBuf, Error> {
    check_destination(dest_dir)?;
    let parent = dest_dir
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::tempdir_in(parent)?;
    let tree = temp.path().join("tree");
    fs::create_dir(&tree)?;
    let mut source = BufReader::new(File::open(cas.path(archive_digest))?);
    let actual = Digest::copy(&mut source, io::sink())?;
    if actual != *archive_digest {
        return Err(dorn_cas::Error::Corrupt {
            expected: *archive_digest,
            actual,
        }
        .into());
    }
    source.rewind()?;
    let mut magic = [0; 6];
    if let Err(error) = source.read_exact(&mut magic) {
        return if error.kind() == io::ErrorKind::UnexpectedEof {
            Err(Error::UnsupportedArchive)
        } else {
            Err(error.into())
        };
    }
    source.rewind()?;
    let mut extraction = Extraction {
        tree,
        paths: BTreeMap::new(),
        links: Vec::new(),
    };
    match &magic {
        [0x1f, 0x8b, ..] => extraction.tar(MultiGzDecoder::new(source))?,
        b"\xfd7zXZ\x00" => {
            let stream = Stream::new_stream_decoder(128 * 1024 * 1024, CONCATENATED)
                .map_err(io::Error::from)?;
            extraction.tar(XzDecoder::new_stream(source, stream))?;
        }
        [b'B', b'Z', b'h', ..] => extraction.tar(MultiBzDecoder::new(source))?,
        [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => {
            let mut decoder = zstd::stream::read::Decoder::with_buffer(source)?;
            decoder.window_log_max(27)?;
            extraction.tar(decoder)?;
        }
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => extraction.zip(source)?,
        _ => return Err(Error::UnsupportedArchive),
    }
    let stripped = match sidecars.map(|sidecars| sidecars.strip_components) {
        None => {
            let mut top = extraction
                .paths
                .values()
                .filter(|(path, _, _)| !path.is_empty() && !path.contains('/'));
            top.next().and_then(|(path, directory, _)| {
                (*directory && top.next().is_none()).then(|| path.clone())
            })
        }
        Some(count) => strip_chain(&extraction.paths, count)?,
    };
    let stripped = stripped.as_deref();
    extraction.finish_links(stripped)?;
    let staged = match stripped {
        Some(dir) => extraction.tree.join(dir),
        None => extraction.tree,
    };
    if let Some(sidecars) = sidecars {
        apply_patches(&staged, &sidecars.patches)?;
    }
    let source_subdir = sidecars.and_then(|sidecars| sidecars.source_subdir.as_deref());
    if let Some(path) = source_subdir {
        let invalid = || Error::SourceSubdir(path.into());
        if path == "." || SourceId::path(path).is_err() {
            return Err(invalid());
        }
        let root = staged.canonicalize()?;
        let dir = staged.join(path).canonicalize().map_err(|_| invalid())?;
        if !dir.starts_with(&root) || !dir.is_dir() {
            return Err(invalid());
        }
    }
    publish(&staged, dest_dir)?;
    Ok(source_subdir.map_or_else(|| dest_dir.into(), |path| dest_dir.join(path)))
}

// shortcut: strips only a single-directory chain, the shape registry archives use;
// merge sibling roots if a release ever needs that.
fn strip_chain(
    paths: &BTreeMap<String, (String, bool, bool)>,
    count: u32,
) -> Result<Option<String>, Error> {
    let mut prefix = String::new();
    for _ in 0..count {
        let mut children = paths.values().filter(|(path, _, _)| {
            !path.is_empty() && path.rsplit_once('/').map_or("", |(parent, _)| parent) == prefix
        });
        prefix = match (children.next(), children.next()) {
            (Some((path, true, _)), None) => path.clone(),
            _ => return Err(Error::Strip(count)),
        };
    }
    Ok((count > 0).then_some(prefix))
}

/// Applies `-p1` patches in order to a freshly extracted tree, which never aliases CAS
/// content. `git apply` rejects paths outside the tree, through symlinks, and any hunk
/// that does not match exactly.
pub fn apply_patches(dir: &Path, patches: &[Vec<u8>]) -> Result<(), Error> {
    // A fresh private directory, so archive content can never name these paths.
    let private = tempfile::tempdir()?;
    let missing = private.path().join("missing");
    for (index, patch) in patches.iter().enumerate() {
        let mut child = Command::new("git")
            // Without --unidiff-zero, context-free hunks anchor to the file start or end.
            .args(["apply", "--whitespace=nowarn", "--unidiff-zero", "-p1", "-"])
            .current_dir(dir)
            // A missing GIT_DIR runs `git apply` outside any repository, so a `.git` shipped
            // in the archive never supplies config (e.g. `core.fsmonitor` commands).
            .env("GIT_DIR", &missing)
            // User config such as `apply.ignoreWhitespace` must not loosen matching.
            .env("GIT_CONFIG_GLOBAL", &missing)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().expect("piped stdin").write_all(patch)?;
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(Error::Patch(
                index + 1,
                String::from_utf8_lossy(&output.stderr).trim().into(),
            ));
        }
    }
    Ok(())
}

fn check_destination(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::DestinationExists(path.into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish(staged: &Path, dest: &Path) -> Result<(), Error> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    match renameat_with(CWD, staged, CWD, dest, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(rustix::io::Errno::EXIST) => Err(Error::DestinationExists(dest.into())),
        Err(err) => Err(io::Error::from(err).into()),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn publish(staged: &Path, dest: &Path) -> Result<(), Error> {
    check_destination(dest)?;
    fs::rename(staged, dest)?;
    Ok(())
}

struct Extraction {
    tree: PathBuf,
    paths: BTreeMap<String, (String, bool, bool)>,
    links: Vec<Link>,
}

struct Link {
    path: String,
    target: String,
    hard: bool,
}

impl Extraction {
    fn tar(&mut self, source: impl Read) -> Result<(), Error> {
        self.tar_with_limit(source, MAX_EXPANDED_BYTES)
    }

    fn tar_with_limit(&mut self, source: impl Read, limit: u64) -> Result<(), Error> {
        let mut archive = tar::Archive::new(source.take(limit + 1));
        let mut remaining = limit;
        for entry in archive.entries()? {
            let mut entry = entry?;
            let kind = entry.header().entry_type();
            if kind.is_pax_global_extensions() {
                continue;
            }
            let path = entry_path(&entry.path_bytes(), kind.is_dir())?;
            self.register(&path, kind.is_dir())?;
            if kind.is_file() {
                let header = entry.header();
                let mode = header.mode()?;
                let modified = UNIX_EPOCH
                    .checked_add(Duration::from_secs(header.mtime()?))
                    .ok_or_else(|| Error::Entry(path.clone()))?;
                self.file(&path, &mut entry, mode, &mut remaining, limit)?
                    .set_modified(modified)?;
            } else if kind.is_symlink() || kind.is_hard_link() {
                let bytes = entry
                    .link_name_bytes()
                    .ok_or_else(|| Error::Entry(path.clone()))?;
                self.link(path, &bytes, kind.is_hard_link())?;
            } else if !kind.is_dir() {
                return Err(Error::Entry(path));
            }
        }
        let mut source = archive.into_inner();
        io::copy(&mut source, &mut io::sink())?;
        if source.limit() == 0 {
            return Err(Error::ExpandedSize(limit));
        }
        Ok(())
    }

    fn zip(&mut self, source: impl Read + Seek) -> Result<(), Error> {
        let mut archive = ZipArchive::new(source)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            let mode = entry.unix_mode().unwrap_or(0);
            let path = entry_path(entry.name_raw(), entry.is_dir())?;
            self.register(&path, entry.is_dir())?;
            match (mode & 0o170000, entry.is_dir()) {
                (0 | 0o040000, true) => {}
                (0 | 0o100000, false) => {
                    self.file(&path, &mut entry, mode, &mut remaining, MAX_EXPANDED_BYTES)?;
                }
                (0o120000, false) => {
                    let mut target = Vec::new();
                    (&mut entry).take(16_385).read_to_end(&mut target)?;
                    if target.len() > 16_384 {
                        return Err(Error::Entry(path));
                    }
                    self.link(path, &target, false)?;
                }
                _ => return Err(Error::Entry(path)),
            }
        }
        let start = archive.central_directory_start();
        let count = archive.len();
        verify_zip_count(archive.into_inner(), start, count)
    }

    fn register(&mut self, path: &str, directory: bool) -> Result<(), Error> {
        for (prefix, is_parent) in path
            .match_indices('/')
            .map(|(index, _)| (&path[..index], true))
            .chain([(path, false)])
        {
            let folded = prefix.to_lowercase();
            let is_dir = is_parent || directory;
            let existing = match self.paths.entry(folded) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    if is_dir && !prefix.is_empty() {
                        fs::create_dir(self.tree.join(prefix))?;
                    }
                    entry.insert((prefix.into(), is_dir, false))
                }
            };
            if existing.0 != prefix || existing.1 != is_dir || (!is_parent && existing.2) {
                return Err(Error::Entry(path.into()));
            }
            existing.2 |= !is_parent;
        }
        Ok(())
    }

    fn file(
        &self,
        path: &str,
        entry: &mut impl Read,
        mode: u32,
        remaining: &mut u64,
        limit: u64,
    ) -> Result<File, Error> {
        let destination = self.tree.join(path);
        let mut file = File::create_new(&destination)?;
        let written = io::copy(&mut entry.take(*remaining + 1), &mut file)?;
        *remaining = remaining
            .checked_sub(written)
            .ok_or(Error::ExpandedSize(limit))?;
        set_executable(&file, mode)?;
        Ok(file)
    }

    fn link(&mut self, path: String, bytes: &[u8], hard: bool) -> Result<(), Error> {
        let target = std::str::from_utf8(bytes).map_err(|_| Error::Entry(path.clone()))?;
        let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
        let mut parts: Vec<_> = if hard || parent.is_empty() {
            Vec::new()
        } else {
            parent.split('/').collect()
        };
        for part in target.split('/') {
            match part {
                "." => {}
                ".." if parts.pop().is_some() => {}
                _ if valid_segment(part) => parts.push(part),
                _ => return Err(Error::Entry(path)),
            }
        }
        let target = parts.join("/");
        self.links.push(Link { path, target, hard });
        Ok(())
    }

    fn finish_links(&self, stripped: Option<&str>) -> Result<(), Error> {
        for link in &self.links {
            if let Some(prefix) = stripped {
                if !link
                    .target
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                {
                    return Err(Error::Entry(link.path.clone()));
                }
            }
        }
        for link in self.links.iter().filter(|link| link.hard) {
            let target = self.tree.join(&link.target);
            if !fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.is_file()) {
                return Err(Error::Entry(link.path.clone()));
            }
            fs::hard_link(target, self.tree.join(&link.path))?;
        }
        for link in self.links.iter().filter(|link| !link.hard) {
            let parent = link.path.rsplit_once('/').map_or("", |(parent, _)| parent);
            let parent: Vec<_> = parent.split('/').filter(|part| !part.is_empty()).collect();
            let target: Vec<_> = link
                .target
                .split('/')
                .filter(|part| !part.is_empty())
                .collect();
            let common = parent
                .iter()
                .zip(&target)
                .take_while(|(a, b)| a == b)
                .count();
            let relative: PathBuf = std::iter::repeat_n("..", parent.len() - common)
                .chain(target[common..].iter().copied())
                .collect();
            let relative = if relative.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &relative
            };
            make_symlink(
                relative,
                &self.tree.join(&link.path),
                self.tree.join(&link.target).is_dir(),
            )
            .map_err(|error| Error::Symlink(link.path.clone(), error))?;
        }
        Ok(())
    }
}

fn entry_path(bytes: &[u8], directory: bool) -> Result<String, Error> {
    let raw = std::str::from_utf8(bytes).map_err(|_| Error::Entry("non-UTF-8 path".into()))?;
    let path = raw.strip_prefix("./").unwrap_or(raw);
    let path = if directory {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    if directory && matches!(raw, "." | "./") {
        return Ok(String::new());
    }
    if path.split('/').all(valid_segment) {
        Ok(path.into())
    } else {
        Err(Error::Entry(raw.into()))
    }
}

fn valid_segment(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    segment != "."
        && SourceId::path(segment).is_ok()
        && !segment.contains(['/', '<', '>', '"', '|', '?', '*'])
        && !segment.ends_with(['.', ' '])
        && !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        && !["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

// zip indexes by filename, silently coalescing duplicate central directory records.
fn verify_zip_count(mut source: impl Read + Seek, start: u64, count: usize) -> Result<(), Error> {
    source.seek(SeekFrom::Start(start))?;
    for _ in 0..count {
        let mut header = [0; 46];
        source.read_exact(&mut header)?;
        let len = |index| i64::from(u16::from_le_bytes([header[index], header[index + 1]]));
        source.seek(SeekFrom::Current(len(28) + len(30) + len(32)))?;
    }
    let mut signature = [0; 4];
    source.read_exact(&mut signature)?;
    if &signature == b"PK\x01\x02" {
        return Err(Error::DuplicateZipEntry);
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable(file: &File, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let existing = file.metadata()?.permissions().mode();
    file.set_permissions(fs::Permissions::from_mode(existing | (mode & 0o111)))
}

#[cfg(not(unix))]
fn set_executable(_: &File, _: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn make_symlink(target: &Path, path: &Path, _: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

#[cfg(windows)]
pub(crate) fn make_symlink(target: &Path, path: &Path, directory: bool) -> io::Result<()> {
    if directory {
        std::os::windows::fs::symlink_dir(target, path)
    } else {
        std::os::windows::fs::symlink_file(target, path)
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn make_symlink(_: &Path, _: &Path, _: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "source symlinks",
    ))
}

#[cfg(test)]
mod tests;
