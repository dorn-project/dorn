//! Stores and verifies immutable content-addressed bytes. Does not interpret artifacts or maintain cache indexes.

use std::{
    fs,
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
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Debug)]
pub struct LocalCas {
    root: PathBuf,
}

impl LocalCas {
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
        let mut temp = tempfile::NamedTempFile::new_in(self.root.join("tmp"))?;
        let digest = Digest::copy(reader, &mut temp)?;
        let hex = digest.hex();
        let (shard, name) = hex.split_at(2);
        let dir = self.root.join("objects").join(shard);
        fs::create_dir_all(&dir)?;
        match temp.persist_noclobber(dir.join(name)) {
            Ok(_) => Ok(digest),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(digest),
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
        let actual = Digest::of(&bytes);
        if &actual != digest {
            return Err(Error::Corrupt {
                expected: *digest,
                actual,
            });
        }
        Ok(bytes)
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
        let hex = digest.hex();
        assert_eq!(
            cas.path(&digest),
            dir.path().join("objects").join(&hex[..2]).join(&hex[2..])
        );
        assert_eq!(cas.read(&digest).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path().join("tmp")).unwrap().count(), 0);
    }

    #[test]
    fn stores_empty_content_and_detects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path()).unwrap();
        let digest = cas.put_bytes(b"").unwrap();
        assert_eq!(digest, Digest::of(b""));
        assert!(cas.read(&digest).unwrap().is_empty());
        fs::write(cas.path(&digest), b"corruption").unwrap();
        assert!(
            matches!(cas.read(&digest), Err(Error::Corrupt { expected, .. }) if expected == digest)
        );
    }
}
