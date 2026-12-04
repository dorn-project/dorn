//! Stores and verifies immutable content-addressed bytes. Does not interpret artifacts or maintain cache indexes.
//!
//! Nothing outside this crate may write under the CAS root. Future garbage collection must
//! clear read-only attributes before deleting objects on Windows.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
};

use boba_core::Digest;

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
        self.put_reader(bytes)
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
