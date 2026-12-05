use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageName, PackageSummary, SourceId};
use serde::{Deserialize, Serialize};
use ureq::{Agent, Body, http::Response};
use url::Url;

use crate::{
    Error, Registry,
    local::{Entry, parse_config, parse_entries, validate_archive},
};

pub struct SparseHttpRegistry {
    base: Url,
    source: SourceId,
    cache: PathBuf,
    offline: bool,
    agent: Agent,
    checked_config: OnceCell<()>,
    indexes: Option<RefCell<BTreeMap<PackageName, Vec<Entry>>>>,
    keys: Vec<ed25519_dalek::VerifyingKey>,
}

#[derive(Serialize, Deserialize)]
struct Cached {
    etag: Option<String>,
    text: Option<String>,
}

impl SparseHttpRegistry {
    pub fn open(base: &str, source: SourceId, cache: &Path, offline: bool) -> Result<Self, Error> {
        Self::open_pinned(base, source, cache, offline, &[])
    }

    pub fn open_pinned(
        base: &str,
        source: SourceId,
        cache: &Path,
        offline: bool,
        pins: &[String],
    ) -> Result<Self, Error> {
        let mut registry = Self::new(base, source, cache, offline, true)?;
        registry.keys = crate::signing::keys(pins)?;
        Ok(registry)
    }

    pub(crate) fn new(
        base: &str,
        source: SourceId,
        cache: &Path,
        offline: bool,
        https_only: bool,
    ) -> Result<Self, Error> {
        let base = format!("{}/", base.trim_end_matches('/'));
        let base = Url::parse(&base).map_err(|e| Error::Index(e.to_string()))?;
        if !is_http_url(&base, https_only) || base.query().is_some() || base.fragment().is_some() {
            return Err(Error::Index(format!("invalid registry base URL: {base}")));
        }
        let cache = cache.join(Digest::of(base.as_str().as_bytes()).hex());
        let agent = Agent::config_builder()
            .https_only(https_only)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .new_agent();
        Ok(Self {
            base,
            source,
            cache,
            offline,
            agent,
            checked_config: OnceCell::new(),
            indexes: None,
            keys: Vec::new(),
        })
    }

    fn get(&self, url: &Url, etag: Option<&str>) -> Result<Response<Body>, Error> {
        let mut request = self.agent.get(url.as_str());
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        request.call().map_err(|e| http_error(url, e))
    }

    pub(crate) fn metadata(&self, relative: &str) -> Result<Option<String>, Error> {
        let path = self.cache.join(relative);
        let previous: Option<Cached> = match fs::read_to_string(&path) {
            Ok(text) => Some(toml::from_str(&text)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let url = self
            .base
            .join(relative)
            .map_err(|e| Error::Index(e.to_string()))?;
        if self.offline {
            return previous
                .map(|entry| entry.text)
                .ok_or_else(|| Error::Offline(url.to_string()));
        }
        let mut response = self.get(
            &url,
            previous.as_ref().and_then(|entry| entry.etag.as_deref()),
        )?;
        let entry = match response.status().as_u16() {
            200 => Cached {
                etag: response
                    .headers()
                    .get("etag")
                    .and_then(|tag| tag.to_str().ok())
                    .map(str::to_owned),
                text: Some(
                    String::from_utf8(
                        response
                            .body_mut()
                            .with_config()
                            .limit(4 * 1024 * 1024)
                            .read_to_vec()
                            .map_err(|e| http_error(&url, e))?,
                    )
                    .map_err(|e| {
                        if relative.ends_with(".sig") {
                            Error::Signature(format!("invalid signature for {relative}"))
                        } else {
                            Error::Index(format!("{relative} is not UTF-8: {e}"))
                        }
                    })?,
                ),
            },
            304 => {
                return previous
                    .map(|entry| entry.text)
                    .ok_or_else(|| http_error(&url, "304 without cached metadata"));
            }
            404 => Cached {
                etag: None,
                text: None,
            },
            _ => return Err(http_error(&url, response.status())),
        };
        let dir = path.parent().ok_or_else(|| Error::Index(relative.into()))?;
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let encoded = toml::to_string(&entry).map_err(|e| Error::Index(e.to_string()))?;
        temp.write_all(encoded.as_bytes())?;
        temp.persist(&path).map_err(|e| e.error)?;
        Ok(entry.text)
    }

    fn archive(&self, location: &str) -> Result<Url, Error> {
        if let Ok(url) = Url::parse(location) {
            if is_http_url(&url, true) && url.fragment().is_none() {
                return Ok(url);
            }
            return Err(Error::Index(format!(
                "expected HTTPS archive URL: {location}"
            )));
        }
        validate_archive(location)?;
        if location.contains(['%', '#']) || location.chars().any(char::is_whitespace) {
            return Err(Error::Index(format!(
                "invalid relative archive URL: {location}"
            )));
        }
        self.base
            .join(location)
            .map_err(|e| Error::Index(e.to_string()))
    }

    /// Reuse verified package indexes for the lifetime of this adapter.
    pub fn memoize_indexes(mut self) -> Self {
        self.indexes = Some(RefCell::default());
        self
    }

    fn entries(&self, name: &PackageName) -> Result<Vec<Entry>, Error> {
        if let Some(indexes) = &self.indexes {
            if let Some(entries) = indexes.borrow().get(name) {
                return Ok(entries.clone());
            }
            let entries = self.load_entries(name)?;
            indexes.borrow_mut().insert(name.clone(), entries.clone());
            Ok(entries)
        } else {
            self.load_entries(name)
        }
    }

    fn load_entries(&self, name: &PackageName) -> Result<Vec<Entry>, Error> {
        if self.checked_config.get().is_none() {
            let text = self
                .metadata("config.toml")?
                .ok_or_else(|| Error::Index("missing config.toml".into()))?;
            let (source, _) = parse_config(&text)?;
            if source != self.source {
                return Err(Error::Index(format!(
                    "index {} identifies as {source}, expected {}",
                    self.base, self.source
                )));
            }
            let _ = self.checked_config.set(());
        }
        let path = format!("index/{name}.toml");
        match self.metadata(&path)? {
            Some(text) => {
                if !self.keys.is_empty() {
                    let signature = match self.metadata(&format!("{path}.sig")) {
                        Ok(signature) => signature,
                        Err(Error::Offline(_)) => None,
                        Err(error) => return Err(error),
                    };
                    crate::signing::verify(
                        &self.keys,
                        &path,
                        text.as_bytes(),
                        signature.as_deref().map(str::as_bytes),
                    )?;
                }
                parse_entries(&text, name, |location| self.archive(location).map(drop))
            }
            None => Ok(Vec::new()),
        }
    }

    fn exact(&self, id: &PackageId) -> Result<Entry, Error> {
        if id.source == self.source {
            if let Some(entry) = self
                .entries(&id.name)?
                .into_iter()
                .find(|entry| entry.version == id.version)
            {
                return Ok(entry);
            }
        }
        Err(Error::MissingSource(id.clone()))
    }
}

pub(crate) fn is_http_url(url: &Url, https_only: bool) -> bool {
    (url.scheme() == "https" || (!https_only && url.scheme() == "http"))
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn http_error(url: &Url, error: impl std::fmt::Display) -> Error {
    Error::Http {
        url: url.to_string(),
        message: error.to_string(),
    }
}

impl Registry for SparseHttpRegistry {
    fn name(&self) -> &str {
        self.base.as_str()
    }

    fn can_prefetch_versions(&self) -> bool {
        self.offline
    }

    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        self.entries(name)?
            .into_iter()
            .filter(|entry| !entry.yanked)
            .map(|entry| {
                let url = self.archive(&entry.archive)?;
                Ok(entry.summary(&self.source, name, Some(url.into())))
            })
            .collect()
    }

    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        let entry = self.exact(id)?;
        let url = self.archive(&entry.archive)?;
        Ok(entry.summary(&self.source, &id.name, Some(url.into())))
    }

    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        if cas.contains(expected) {
            cas.verify(expected)?;
            return Ok(*expected);
        }
        if self.offline {
            return Err(Error::Offline(format!("{id:?} ({expected})")));
        }
        let entry = self.exact(id)?;
        if entry.checksum != *expected {
            return Err(Error::Checksum {
                expected: *expected,
                actual: entry.checksum,
            });
        }
        let url = self.archive(&entry.archive)?;
        let response = self.get(&url, None)?;
        match response.status().as_u16() {
            200 => cas.put_reader_expect(response.into_body().into_reader(), expected)?,
            404 => return Err(Error::MissingSource(id.clone())),
            _ => return Err(http_error(&url, response.status())),
        }
        Ok(*expected)
    }
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use dorn_core::{DEFAULT_REGISTRY_URL, Version};
    use ed25519_dalek::{Signer, SigningKey};
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        thread,
    };

    use super::*;

    #[test]
    fn pinned_keys_verify_exact_bytes_and_reject_tampering_and_missing_signatures() {
        let retired = SigningKey::from_bytes(&[1; 32]);
        let active = SigningKey::from_bytes(&[2; 32]);
        let pins = [&retired, &active].map(|key| {
            format!(
                "ed25519:{}",
                STANDARD.encode(key.verifying_key().as_bytes())
            )
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let source = SourceId::default_registry();
        let cache = tempfile::tempdir().unwrap();
        let mut registry =
            SparseHttpRegistry::new(&base, source.clone(), cache.path(), false, false).unwrap();
        registry.keys = crate::signing::keys(&pins).unwrap();
        let mut offline =
            SparseHttpRegistry::new(&base, source, cache.path(), true, false).unwrap();
        offline.keys = registry.keys.clone();
        let config = format!(
            "index = 1\nprotocol = 'dorn'\nurl = '{DEFAULT_REGISTRY_URL}'\nkeys = ['{}']\n",
            pins[1]
        );
        let entry = format!(
            "[[version]]\nversion = '1.0.0'\nchecksum = '{}'\narchive = 'archive.tar.gz'\n",
            Digest::of(b"archive")
        );
        let signature = STANDARD.encode(active.sign(entry.as_bytes()).to_bytes());
        let altered = entry.replace("archive.tar.gz", "changed.tar.gz");
        let server = thread::spawn(move || {
            for (path, status, body) in [
                ("config.toml", "200 OK", config.as_str()),
                ("index/pkg.toml", "200 OK", entry.as_str()),
                ("index/pkg.toml.sig", "200 OK", signature.as_str()),
                ("index/pkg.toml", "200 OK", altered.as_str()),
                ("index/pkg.toml.sig", "200 OK", signature.as_str()),
                ("index/unsigned.toml", "200 OK", entry.as_str()),
                ("index/unsigned.toml.sig", "404 Not Found", ""),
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
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let name = "pkg".parse().unwrap();
        let packages = registry.versions(&name).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(offline.versions(&name).unwrap(), packages);
        assert!(matches!(registry.versions(&name), Err(Error::Signature(_))));
        assert!(matches!(offline.versions(&name), Err(Error::Signature(_))));
        assert!(matches!(
            registry.versions(&"unsigned".parse().unwrap()),
            Err(Error::Signature(_))
        ));
        assert!(crate::signing::keys(&["ed25519:bad".into()]).is_err());
        server.join().unwrap();
    }

    #[test]
    fn memoized_index_serves_resolver_and_exact_lookups_without_another_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let config = format!("index = 1\nprotocol = 'dorn'\nurl = '{DEFAULT_REGISTRY_URL}'\n");
        let entry = format!(
            "[[version]]\nversion = '1.0.0'\nchecksum = '{}'\narchive = 'archive.tar.gz'\n",
            Digest::of(b"archive")
        );
        let server = thread::spawn(move || {
            for (path, body) in [("config.toml", config), ("index/pkg.toml", entry)] {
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
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let cache = tempfile::tempdir().unwrap();
        let registry = SparseHttpRegistry::new(
            &base,
            SourceId::default_registry(),
            cache.path(),
            false,
            false,
        )
        .unwrap()
        .memoize_indexes();
        let name = "pkg".parse().unwrap();
        let versions = registry.versions(&name).unwrap();
        server.join().unwrap();
        assert_eq!(registry.versions(&name).unwrap(), versions);
        assert_eq!(registry.package(&versions[0].id).unwrap(), versions[0]);
    }

    #[test]
    fn revalidates_indexes_maps_404_and_verifies_streams() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/fixture/", listener.local_addr().unwrap());
        let digest = Digest::of(b"right");
        let source = SourceId::default_registry();
        let config = format!("index = 1\nprotocol = 'dorn'\nurl = '{DEFAULT_REGISTRY_URL}'\n");
        let package = format!(
            "[[version]]\nversion = '1.0.0'\nchecksum = '{digest}'\narchive = 'archive.tar.gz'\n"
        );
        let server = thread::spawn(move || {
            for (path, tag, status, etag, body) in [
                ("config.toml", "", "200 OK", "", config.as_str()),
                (
                    "index/ns/pkg.toml",
                    "",
                    "200 OK",
                    "ETag: \"a\"\r\n",
                    package.as_str(),
                ),
                ("index/ns/pkg.toml", "\"a\"", "304 Not Modified", "", ""),
                ("index/unknown.toml", "", "404 Not Found", "", ""),
                ("index/ns/pkg.toml", "\"a\"", "304 Not Modified", "", ""),
                ("archive.tar.gz", "", "200 OK", "", "wrong"),
                ("index/ns/pkg.toml", "\"a\"", "304 Not Modified", "", ""),
                ("archive.tar.gz", "", "200 OK", "", "right"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut stream_read = BufReader::new(&mut stream);
                let mut line = String::new();
                stream_read.read_line(&mut line).unwrap();
                assert_eq!(line, format!("GET /fixture/{path} HTTP/1.1\r\n"));
                let mut found = String::new();
                loop {
                    line.clear();
                    assert_ne!(stream_read.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("if-none-match") {
                            found = value.trim().into();
                        }
                    }
                }
                assert_eq!(found, tag);
                write!(stream, "HTTP/1.1 {status}\r\n{etag}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let cache = tempfile::tempdir().unwrap();
        let registry =
            SparseHttpRegistry::new(&base, source.clone(), cache.path(), false, false).unwrap();
        let id = PackageId {
            name: "ns/pkg".parse().unwrap(),
            source: source.clone(),
            version: Version::new(1, 0, 0),
        };
        let missing = PackageId {
            name: "unknown".parse().unwrap(),
            ..id.clone()
        };
        let versions = registry.versions(&id.name).unwrap();
        assert_eq!(versions[0].id, id);
        assert_eq!(registry.package(&id).unwrap(), versions[0]);
        assert!(matches!(
            registry.package(&missing),
            Err(Error::MissingSource(_))
        ));
        let cas = LocalCas::open(cache.path().join("cas")).unwrap();
        assert!(matches!(
            registry.fetch_source(&id, &digest, &cas),
            Err(Error::Cas(dorn_cas::Error::DigestMismatch { .. }))
        ));
        assert!(!cas.contains(&digest) && !cas.contains(&Digest::of(b"wrong")));
        assert_eq!(registry.fetch_source(&id, &digest, &cas).unwrap(), digest);
        server.join().unwrap();
        let offline = SparseHttpRegistry::new(&base, source, cache.path(), true, false).unwrap();
        assert_eq!(offline.versions(&id.name).unwrap(), versions);
        assert!(offline.versions(&missing.name).unwrap().is_empty());
        assert_eq!(offline.fetch_source(&id, &digest, &cas).unwrap(), digest);
        assert!(matches!(
            offline.fetch_source(&id, &Digest::of(b"uncached"), &cas),
            Err(Error::Offline(_))
        ));
        assert!(SparseHttpRegistry::open(&base, id.source, cache.path(), false).is_err());
    }
}
