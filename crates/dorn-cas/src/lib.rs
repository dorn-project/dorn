//! Stores and verifies immutable content-addressed bytes. Does not interpret artifacts or maintain cache indexes.
//!
//! Nothing outside this crate may write under the CAS root.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
    time::{Duration, SystemTime},
};

use dorn_core::Digest;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("CAS I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("CAS object {expected} contains bytes with digest {actual}")]
    Corrupt { expected: Digest, actual: Digest },
    #[error("CAS input checksum mismatch: expected {expected}, got {actual}")]
    DigestMismatch { expected: Digest, actual: Digest },
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Debug)]
pub struct LocalCas {
    root: PathBuf,
}

impl LocalCas {
    /// Keep GC out while a caller resolves, publishes, or materializes references.
    pub fn lock(&self, exclusive: bool) -> Result<File, Error> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("gc.lock"))?;
        if exclusive {
            fs2::FileExt::lock_exclusive(&file)?;
        } else {
            fs2::FileExt::lock_shared(&file)?;
        }
        Ok(file)
    }

    pub fn verify_all(&self) -> Result<usize, Error> {
        let objects = self.objects()?;
        for (digest, _) in &objects {
            self.verify(digest)?;
        }
        Ok(objects.len())
    }

    pub fn stats(&self) -> Result<(usize, u64), Error> {
        let objects = self.objects()?;
        Ok((
            objects.len(),
            objects.iter().map(|(_, metadata)| metadata.len()).sum(),
        ))
    }

    /// Sweep with the exclusive cache lock held by the caller.
    pub fn sweep(&self, marked: &BTreeSet<Digest>, dry_run: bool) -> Result<(usize, u64), Error> {
        let now = SystemTime::now();
        let mut count = 0;
        let mut bytes = 0;
        for (digest, metadata) in self.objects()? {
            if marked.contains(&digest)
                || now.duration_since(metadata.modified()?).unwrap_or_default()
                    < Duration::from_secs(3600)
            {
                continue;
            }
            if !dry_run {
                let path = self.path(&digest);
                #[cfg(windows)]
                #[allow(
                    clippy::permissions_set_readonly_false,
                    reason = "Windows requires clearing the read-only attribute before deleting"
                )]
                {
                    let original = metadata.permissions();
                    if original.readonly() {
                        let mut writable = original.clone();
                        writable.set_readonly(false);
                        fs::set_permissions(&path, writable)?;
                        if let Err(error) = fs::remove_file(&path) {
                            fs::set_permissions(&path, original)?;
                            return Err(error.into());
                        }
                    } else {
                        fs::remove_file(path)?;
                    }
                }
                #[cfg(not(windows))]
                fs::remove_file(path)?;
            }
            count += 1;
            bytes += metadata.len();
        }
        Ok((count, bytes))
    }

    fn objects(&self) -> Result<Vec<(Digest, fs::Metadata)>, Error> {
        let mut objects = Vec::new();
        for shard in fs::read_dir(self.root.join("objects"))? {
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
                if let Ok(digest) = format!("blake3:{prefix}{suffix}").parse() {
                    if self.path(&digest) == entry.path() && entry.file_type()?.is_file() {
                        objects.push((digest, entry.metadata()?));
                    }
                }
            }
        }
        objects.sort_unstable_by_key(|(digest, _)| *digest);
        Ok(objects)
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        fs::create_dir_all(root.join("tmp"))?;
        fs::create_dir_all(root.join("objects"))?;
        Ok(Self { root })
    }

    pub fn put_bytes(&self, bytes: &[u8]) -> Result<Digest, Error> {
        let digest = Digest::of(bytes);
        if self.contains(&digest) {
            return Ok(digest);
        }
        let mut temp = tempfile::NamedTempFile::new_in(self.root.join("tmp"))?;
        io::Write::write_all(&mut temp, bytes)?;
        self.publish(temp, digest)
    }

    pub fn put_reader(&self, reader: impl Read) -> Result<Digest, Error> {
        self.ingest(reader, None)
    }

    /// Verify incoming bytes before publishing them under the expected digest.
    pub fn put_reader_expect(&self, reader: impl Read, expected: &Digest) -> Result<(), Error> {
        self.ingest(reader, Some(*expected)).map(|_| ())
    }

    fn ingest(&self, reader: impl Read, expected: Option<Digest>) -> Result<Digest, Error> {
        let mut temp = tempfile::NamedTempFile::new_in(self.root.join("tmp"))?;
        let digest = Digest::copy(reader, &mut temp)?;
        if let Some(expected) = expected {
            if expected != digest {
                return Err(Error::DigestMismatch {
                    expected,
                    actual: digest,
                });
            }
        }
        self.publish(temp, digest)
    }

    fn publish(&self, temp: tempfile::NamedTempFile, digest: Digest) -> Result<Digest, Error> {
        let hex = digest.hex();
        let (shard, name) = hex.split_at(2);
        let dir = self.root.join("objects").join(shard);
        fs::create_dir_all(&dir)?;
        let destination = dir.join(name);
        if destination.is_file() {
            return Ok(digest);
        }
        match temp.persist_noclobber(&destination) {
            Ok(file) => {
                let protect = || {
                    let mut permissions = file.metadata()?.permissions();
                    permissions.set_readonly(true);
                    fs::set_permissions(&destination, permissions)
                };
                if let Err(error) = protect() {
                    drop(file);
                    fs::remove_file(destination)?;
                    return Err(error.into());
                }
                Ok(digest)
            }
            Err(error)
                if error.error.kind() == io::ErrorKind::AlreadyExists && destination.is_file() =>
            {
                Ok(digest)
            }
            Err(error) => Err(error.error.into()),
        }
    }

    pub fn contains(&self, digest: &Digest) -> bool {
        self.path(digest).is_file()
    }

    pub fn path(&self, digest: &Digest) -> PathBuf {
        let hex = digest.hex();
        let (shard, name) = hex.split_at(2);
        self.root.join("objects").join(shard).join(name)
    }

    pub fn read(&self, digest: &Digest) -> Result<Vec<u8>, Error> {
        let bytes = fs::read(self.path(digest))?;
        Self::check(*digest, Digest::of(&bytes))?;
        Ok(bytes)
    }

    pub fn verify(&self, digest: &Digest) -> Result<(), Error> {
        let actual = Digest::copy(File::open(self.path(digest))?, io::sink())?;
        Self::check(*digest, actual)
    }

    fn check(expected: Digest, actual: Digest) -> Result<(), Error> {
        if actual != expected {
            return Err(Error::Corrupt { expected, actual });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_streams_and_repeated_content() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path()).unwrap();
        let bytes = vec![42; 16_400];
        let digest = Digest::of(&bytes);
        assert!(!cas.contains(&digest));
        assert!(
            matches!(cas.read(&digest), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        assert_eq!(cas.put_reader(bytes.as_slice()).unwrap(), digest);
        assert_eq!(cas.put_bytes(&bytes).unwrap(), digest);
        assert!(cas.contains(&digest));
        assert!(
            fs::metadata(cas.path(&digest))
                .unwrap()
                .permissions()
                .readonly()
        );
        cas.verify(&digest).unwrap();
        let hex = digest.hex();
        assert_eq!(
            cas.path(&digest),
            dir.path().join("objects").join(&hex[..2]).join(&hex[2..])
        );
        assert_eq!(cas.read(&digest).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path().join("tmp")).unwrap().count(), 0);
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn stores_empty_content_and_detects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path()).unwrap();
        let digest = cas.put_bytes(b"").unwrap();
        assert_eq!(digest, Digest::of(b""));
        assert!(cas.read(&digest).unwrap().is_empty());
        let path = cas.path(&digest);
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
        fs::write(cas.path(&digest), b"corruption").unwrap();
        assert!(
            matches!(cas.read(&digest), Err(Error::Corrupt { expected, .. }) if expected == digest)
        );
        assert!(
            matches!(cas.verify(&digest), Err(Error::Corrupt { expected, .. }) if expected == digest)
        );
    }

    #[test]
    fn checks_expected_digest_before_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path()).unwrap();
        let expected = Digest::of(b"right");
        let actual = Digest::of(b"wrong");
        assert!(
            matches!(cas.put_reader_expect(b"wrong".as_slice(), &expected),
            Err(Error::DigestMismatch { expected: want, actual: got }) if want == expected && got == actual)
        );
        assert!(!cas.contains(&expected));
        assert!(!cas.contains(&actual));
        assert_eq!(fs::read_dir(dir.path().join("tmp")).unwrap().count(), 0);
        cas.put_reader_expect(b"right".as_slice(), &expected)
            .unwrap();
        cas.put_reader_expect(b"right".as_slice(), &expected)
            .unwrap();
        cas.verify(&expected).unwrap();
    }
}
