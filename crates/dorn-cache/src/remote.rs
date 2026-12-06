use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use dorn_abi::AbiProfile;
use dorn_cas::LocalCas;
use dorn_core::Digest;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use ureq::Agent;
use url::Url;

use crate::{
    ArtifactManifest, BinaryCache, BuildKey, BuildKeyInput, Error, LocalBinaryCache, local::decode,
};

pub struct RemoteBinaryCache<'a> {
    local: &'a LocalBinaryCache<'a>,
    base: Url,
    agent: Agent,
    keys: Vec<VerifyingKey>,
}

impl<'a> RemoteBinaryCache<'a> {
    pub fn open(
        local: &'a LocalBinaryCache<'a>,
        base: &str,
        pins: &[String],
    ) -> Result<Self, Error> {
        Self::new(local, base, pins, true)
    }

    fn new(
        local: &'a LocalBinaryCache<'a>,
        base: &str,
        pins: &[String],
        https_only: bool,
    ) -> Result<Self, Error> {
        let base = Url::parse(&format!("{}/", base.trim_end_matches('/'))).map_err(remote)?;
        if base.query().is_some()
            || base.fragment().is_some()
            || !base.username().is_empty()
            || base.password().is_some()
            || !(base.scheme() == "file" && base.to_file_path().is_ok()
                || (base.scheme() == "https" || (!https_only && base.scheme() == "http"))
                    && base.host().is_some())
        {
            return Err(remote("expected an HTTPS or local file URL"));
        }
        let agent = Agent::config_builder()
            .https_only(https_only)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .new_agent();
        let keys = pins
            .iter()
            .map(|pin| {
                pin.strip_prefix("ed25519:")
                    .and_then(|encoded| STANDARD.decode(encoded).ok())
                    .and_then(|bytes| bytes.try_into().ok())
                    .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
                    .filter(|key| !key.is_weak())
                    .ok_or_else(|| remote("invalid Ed25519 public key"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            local,
            base,
            agent,
            keys,
        })
    }

    fn get(&self, path: &str) -> Result<Option<Box<dyn Read>>, Error> {
        let url = self.base.join(path).map_err(remote)?;
        if let Ok(file) = url.to_file_path() {
            match File::open(file) {
                Ok(file) => Ok(Some(Box::new(file))),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err.into()),
            }
        } else {
            let response = self.agent.get(url.as_str()).call().map_err(remote)?;
            match response.status().as_u16() {
                200 => Ok(Some(Box::new(response.into_body().into_reader()))),
                404 => Ok(None),
                status => Err(remote(format!("GET {url}: HTTP {status}"))),
            }
        }
    }

    fn small(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(reader) = self.get(path)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        reader.take(1025).read_to_end(&mut bytes)?;
        if bytes.len() > 1024 {
            return Err(remote(format!("oversized index or signature at {path}")));
        }
        Ok(Some(bytes))
    }

    fn import(&self, digest: &Digest) -> Result<bool, Error> {
        let cas = self.local.cas;
        if cas.contains(digest) {
            cas.verify(digest)?;
        } else {
            let Some(reader) = self.get(&sharded("objects", &digest.hex()))? else {
                return Ok(false);
            };
            cas.put_reader_expect(reader, digest)?;
        }
        Ok(true)
    }

    pub fn push(&self, key: &BuildKey, seed_file: &Path) -> Result<(), Error> {
        let mut seed = [0; 32];
        let mut file = File::open(seed_file)?;
        file.read_exact(&mut seed)?;
        if file.read(&mut [0])? != 0 {
            return Err(remote("the signing key must contain exactly 32 raw bytes"));
        }
        let signer = SigningKey::from_bytes(&seed);
        seed.fill(0);
        if !self.keys.contains(&signer.verifying_key()) {
            return Err(remote(
                "the signing key does not match a configured remote pin",
            ));
        }
        let digest: Digest = fs::read_to_string(self.local.index_path(key))?
            .trim()
            .parse()?;
        let manifest = decode(&self.local.cas.read(&digest)?)?;
        for object in manifest
            .files
            .iter()
            .map(|file| file.digest)
            .chain([digest])
        {
            self.upload_object(&object)?;
        }
        let path = sharded("index", &key.hex());
        let index = format!("{digest}\n");
        self.put(&path, index.as_bytes())?;
        let signature = STANDARD.encode(
            signer
                .sign(&signed_bytes(&path, index.as_bytes()))
                .to_bytes(),
        );
        self.put(&format!("{path}.sig"), signature.as_bytes())
    }

    fn upload_object(&self, digest: &Digest) -> Result<(), Error> {
        let cas = self.local.cas;
        cas.verify(digest)?;
        let path = sharded("objects", &digest.hex());
        if let Ok(root) = self.base.to_file_path() {
            let remote_cas = LocalCas::open(root)?;
            remote_cas.put_reader_expect(File::open(cas.path(digest))?, digest)?;
            remote_cas.verify(digest)?;
        } else {
            let url = self.base.join(&path).map_err(remote)?;
            let file = File::open(cas.path(digest))?;
            let length = file.metadata()?.len();
            if !self.put_http(&url, ureq::SendBody::from_owned_reader(file), length)? {
                let reader = self
                    .get(&path)?
                    .ok_or_else(|| remote("object disappeared after PUT conflict"))?;
                if Digest::copy(reader, io::sink())? != *digest {
                    return Err(remote("remote object does not match its digest"));
                }
            }
        }
        Ok(())
    }

    fn put(&self, path: &str, bytes: &[u8]) -> Result<(), Error> {
        let url = self.base.join(path).map_err(remote)?;
        if let Ok(file) = url.to_file_path() {
            let dir = file.parent().ok_or_else(|| remote("invalid destination"))?;
            fs::create_dir_all(dir)?;
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            temp.write_all(bytes)?;
            match temp.persist_noclobber(file) {
                Ok(_) => return Ok(()),
                Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.error.into()),
            }
        } else if self.put_http(&url, bytes, bytes.len() as u64)? {
            return Ok(());
        }
        if self.small(path)?.as_deref() != Some(bytes) {
            return Err(remote(format!("refusing to replace existing {path}")));
        }
        Ok(())
    }

    fn put_http(&self, url: &Url, body: impl ureq::AsSendBody, length: u64) -> Result<bool, Error> {
        let response = self
            .agent
            .put(url.as_str())
            .header("If-None-Match", "*")
            .header("Content-Length", length.to_string())
            .send(body)
            .map_err(remote)?;
        match response.status().as_u16() {
            200 | 201 | 204 => Ok(true),
            409 | 412 => Ok(false),
            status => Err(remote(format!("PUT {url}: HTTP {status}"))),
        }
    }
}

impl BinaryCache for RemoteBinaryCache<'_> {
    fn lookup(&self, key: &BuildKey) -> Result<Option<ArtifactManifest>, Error> {
        if let Some(manifest) = self.local.lookup(key)? {
            return Ok(Some(manifest));
        }
        let path = sharded("index", &key.hex());
        let Some(index) = self.small(&path)? else {
            return Ok(None);
        };
        let signature = self
            .small(&format!("{path}.sig"))?
            .and_then(|bytes| {
                STANDARD
                    .decode(std::str::from_utf8(&bytes).ok()?.trim())
                    .ok()
            })
            .and_then(|bytes| Signature::from_slice(&bytes).ok());
        let message = signed_bytes(&path, &index);
        if !signature.is_some_and(|signature| {
            self.keys
                .iter()
                .any(|key| key.verify_strict(&message, &signature).is_ok())
        }) {
            eprintln!("warning: ignoring unsigned or untrusted remote cache entry {path}");
            return Ok(None);
        }
        let digest: Digest = std::str::from_utf8(&index)
            .map_err(remote)?
            .trim()
            .parse()?;
        if !self.import(&digest)? {
            return Ok(None);
        }
        let manifest = decode(&self.local.cas.read(&digest)?)?;
        for file in &manifest.files {
            if !self.import(&file.digest)? {
                return Ok(None);
            }
        }
        self.local.publish(key, digest)?;
        Ok(Some(manifest))
    }

    fn store(&self, key: &BuildKey, manifest: &ArtifactManifest) -> Result<(), Error> {
        self.local.store(key, manifest)
    }

    fn compatible_key(
        &self,
        input: &BuildKeyInput,
        abi: &AbiProfile,
        c_only: bool,
    ) -> Result<Option<BuildKey>, Error> {
        self.local.compatible_key(input, abi, c_only)
    }
}

fn signed_bytes(path: &str, bytes: &[u8]) -> Vec<u8> {
    [b"dorn-remote-cache-v1\n", path.as_bytes(), b"\n", bytes].concat()
}

fn sharded(kind: &str, hex: &str) -> String {
    format!("{kind}/{}/{}", &hex[..2], &hex[2..])
}

fn remote(error: impl std::fmt::Display) -> Error {
    Error::Remote(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };

    use super::*;

    #[test]
    fn http_lookup_requires_a_key_bound_signature_and_verifies_objects() {
        let key = BuildKey(Digest::of(b"build"));
        let other = BuildKey(Digest::of(b"other"));
        let index_path = sharded("index", &key.hex());
        let other_path = sharded("index", &other.hex());
        let signer = SigningKey::from_bytes(&[42; 32]);
        let pin = format!(
            "ed25519:{}",
            STANDARD.encode(signer.verifying_key().as_bytes())
        );
        let blob = b"artifact";
        let blob_digest = Digest::of(blob);
        let manifest = format!(
            "schema = 1\nnon_hermetic = false\n[[files]]\npath = 'lib/data'\ndigest = '{blob_digest}'\nexecutable = false\nneeds_relocation = false\n"
        );
        let digest = Digest::of(manifest.as_bytes());
        let index = format!("{digest}\n");
        let signature = STANDARD.encode(
            signer
                .sign(&signed_bytes(&index_path, index.as_bytes()))
                .to_bytes(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let m = sharded("objects", &digest.hex());
            let b = sharded("objects", &blob_digest.hex());
            for (path, status, body) in [
                (index_path.clone(), "200 OK", index.as_bytes()),
                (format!("{index_path}.sig"), "404 Not Found", b""),
                (other_path.clone(), "200 OK", index.as_bytes()),
                (format!("{other_path}.sig"), "200 OK", signature.as_bytes()),
                (index_path.clone(), "200 OK", index.as_bytes()),
                (format!("{index_path}.sig"), "200 OK", signature.as_bytes()),
                (m, "200 OK", manifest.as_bytes()),
                (b.clone(), "200 OK", b"corrupt"),
                (index_path.clone(), "200 OK", index.as_bytes()),
                (format!("{index_path}.sig"), "200 OK", signature.as_bytes()),
                (b, "200 OK", blob),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                assert_eq!(
                    lines.next().unwrap().unwrap(),
                    format!("GET /{path} HTTP/1.1")
                );
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(dir.path().join("cas")).unwrap();
        let local = LocalBinaryCache {
            root: dir.path().join("cache"),
            cas: &cas,
        };
        let remote = RemoteBinaryCache::new(&local, &base, &[pin], false).unwrap();
        assert_eq!(remote.lookup(&key).unwrap(), None);
        assert_eq!(remote.lookup(&other).unwrap(), None);
        assert!(!cas.contains(&digest));
        assert!(matches!(
            remote.lookup(&key),
            Err(Error::Cas(dorn_cas::Error::DigestMismatch { .. }))
        ));
        assert!(!cas.contains(&blob_digest));
        assert_eq!(local.lookup(&key).unwrap(), None);
        assert_eq!(
            remote.lookup(&key).unwrap().unwrap().files[0].digest,
            blob_digest
        );
        server.join().unwrap();
        assert_eq!(remote.lookup(&key).unwrap(), local.lookup(&key).unwrap());
    }
}
