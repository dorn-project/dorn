//! Archive verification, BLAKE3 pinning, strip_components detection, and persistent caching.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Cursor, Read},
    net::IpAddr,
    path::Path,
    time::Duration,
};

use bzip2::read::MultiBzDecoder;
use dorn_core::Digest;
use flate2::read::MultiGzDecoder;
use liblzma::{
    read::XzDecoder,
    stream::{CONCATENATED, Stream},
};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest as _, Sha256, Sha512};
use tar::Archive;
use ureq::{
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use zip::ZipArchive;

/// Verified properties of a remote source archive.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct VerifiedArchive {
    /// HTTPS location used to verify a source whose metadata listed HTTP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    pub blake3: Digest,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub strip_components: u32,
    pub size_bytes: u64,
    /// Top-level file names at the archive root after applying `strip_components`
    /// (populated for completeness checks such as `CMakeLists.txt`, `meson.build`, `configure`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub root_files: BTreeSet<String>,
    /// True once `root_files` has been inspected (distinguishes an empty root from legacy cache entries).
    #[serde(default)]
    pub root_files_checked: bool,
}

/// Persistent JSON cache keyed by `"<url>|<sha256_or_empty>|<sha512_or_empty>"`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ArchiveCache {
    pub entries: BTreeMap<String, VerifiedArchive>,
}

#[derive(Clone, Copy)]
pub struct ExpectedHashes<'a> {
    pub sha1: Option<&'a str>,
    pub sha256: Option<&'a str>,
    pub sha512: Option<&'a str>,
    pub allow_unpinned: bool,
}

impl ExpectedHashes<'_> {
    fn is_pinned(self) -> bool {
        self.sha1.is_some() || self.sha256.is_some() || self.sha512.is_some()
    }
    pub fn key(self, url: &str, version: &dorn_core::Version) -> String {
        let key = ArchiveCache::key(url, self.sha256, self.sha512);
        if let Some(sha1) = self.sha1 {
            format!("{key}|sha1:{sha1}")
        } else if self.allow_unpinned && self.sha256.is_none() && self.sha512.is_none() {
            format!("{key}|computed:{version}")
        } else {
            key
        }
    }

    fn check_required(self) -> Result<(), String> {
        if self.allow_unpinned || self.is_pinned() {
            Ok(())
        } else {
            Err("missing upstream archive hash".into())
        }
    }
}

pub(crate) fn source_metadata(url: &str, expected: ExpectedHashes<'_>) -> Result<String, String> {
    expected.check_required()?;
    let original = crate::model::validate_source_url(url)
        .ok_or_else(|| format!("invalid source URL: {url}"))?;
    if original.starts_with("http://") && !expected.is_pinned() {
        return Err("HTTP source metadata requires an upstream hash".into());
    }
    Ok(original)
}

impl ArchiveCache {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path).map_err(|e| format!("read cache: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("parse cache: {e}"))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create cache dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("encode cache: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write cache tmp: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("rename cache: {e}"))
    }

    pub fn key(url: &str, sha256: Option<&str>, sha512: Option<&str>) -> String {
        format!("{url}|{}|{}", sha256.unwrap_or(""), sha512.unwrap_or(""))
    }

    pub fn get(
        &self,
        url: &str,
        sha256: Option<&str>,
        sha512: Option<&str>,
    ) -> Option<&VerifiedArchive> {
        self.entries.get(&Self::key(url, sha256, sha512))
    }

    pub fn insert(
        &mut self,
        url: &str,
        sha256: Option<&str>,
        sha512: Option<&str>,
        verified: VerifiedArchive,
    ) {
        self.entries
            .insert(Self::key(url, sha256, sha512), verified);
    }
}

#[derive(Debug)]
struct PublicArchiveResolver;

impl Resolver for PublicArchiveResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if addresses
            .iter()
            .any(|address| private_destination(address.ip()))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("private destination: {}", uri.host().unwrap_or_default()),
            )
            .into());
        }
        Ok(addresses)
    }
}

fn private_destination(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_unspecified() || ip.is_loopback() || ip.is_private() || ip.is_link_local()
        }
        IpAddr::V6(ip) => {
            ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|ip| private_destination(ip.into()))
        }
    }
}

fn archive_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        // A proxy could resolve the archive host without consulting our resolver.
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(45)))
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), PublicArchiveResolver)
}

/// Download an archive over HTTPS, verify expected hashes, and inspect its layout.
pub fn fetch_and_verify(
    url: &str,
    fallback: Option<&str>,
    expected: ExpectedHashes<'_>,
) -> Result<VerifiedArchive, String> {
    let agent = archive_agent();
    verify_with_fallback(url, fallback, expected, |url| download(&agent, url))
}

fn verify_with_fallback(
    url: &str,
    fallback: Option<&str>,
    expected: ExpectedHashes<'_>,
    mut download: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<VerifiedArchive, String> {
    verify_download(url, expected, &mut download).or_else(|primary| {
        let Some(fallback) = fallback.filter(|_| expected.is_pinned()) else {
            return Err(primary);
        };
        let mut verified = verify_download(fallback, expected, download)
            .map_err(|secondary| format!("{url}: {primary}; {fallback}: {secondary}"))?;
        if verified.download_url.is_none() {
            verified.download_url = Some(fallback.to_owned());
        }
        Ok(verified)
    })
}

fn verify_download(
    url: &str,
    expected: ExpectedHashes<'_>,
    mut download: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<VerifiedArchive, String> {
    let original = source_metadata(url, expected)?;
    if let Some(rest) = original.strip_prefix("http://") {
        let upgraded = format!("https://{rest}");
        let mirror = rest
            .strip_prefix("ftp.gnu.org/gnu/")
            .map(|path| format!("https://ftpmirror.gnu.org/{path}"));
        let mut errors = Vec::new();
        for location in std::iter::once(upgraded).chain(mirror) {
            match download(&location).and_then(|bytes| verify_hashes(&bytes, expected)) {
                Ok(mut verified) => {
                    verified.download_url = Some(location);
                    return Ok(verified);
                }
                Err(error) => errors.push(format!("{location}: {error}")),
            }
        }
        return Err(errors.join("; "));
    }
    verify_hashes(&download(&original)?, expected)
}

fn download(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    let mut raw_bytes = None;
    const MAX_BYTES: u64 = 256 * 1024 * 1024;
    for attempt in 0..2 {
        match agent.get(url).call() {
            Ok(resp) => {
                let mut buf = Vec::new();
                // Cap single archive read at 256 MiB to prevent runaway memory usage.
                match resp
                    .into_body()
                    .into_reader()
                    .take(MAX_BYTES + 1)
                    .read_to_end(&mut buf)
                {
                    Ok(_) => {
                        if buf.len() as u64 > MAX_BYTES {
                            return Err(
                                "source archive exceeds the 256 MiB verification limit".into()
                            );
                        }
                        raw_bytes = Some(buf);
                        break;
                    }
                    Err(e) => last_err = format!("read body: {e}"),
                }
            }
            Err(e) => last_err = format!("HTTP fetch failed: {e}"),
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    raw_bytes.ok_or(last_err)
}

/// Verify raw archive bytes in memory (used by both live fetches and offline tests).
pub fn verify_archive_bytes(
    bytes: &[u8],
    expected_sha256: Option<&str>,
    expected_sha512: Option<&str>,
) -> Result<VerifiedArchive, String> {
    verify_hashes(
        bytes,
        ExpectedHashes {
            sha1: None,
            sha256: expected_sha256,
            sha512: expected_sha512,
            allow_unpinned: false,
        },
    )
}

fn verify_hashes(bytes: &[u8], expected: ExpectedHashes<'_>) -> Result<VerifiedArchive, String> {
    expected.check_required()?;
    if let Some(exp) = expected.sha1 {
        let actual = hex_lower(&Sha1::digest(bytes));
        if !actual.eq_ignore_ascii_case(exp) {
            return Err(format!("SHA-1 mismatch: expected {exp}, got {actual}"));
        }
    }
    let actual_sha256 = hex_lower(&Sha256::digest(bytes));
    let actual_sha512 = hex_lower(&Sha512::digest(bytes));

    if let Some(exp) = expected.sha256 {
        if !actual_sha256.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "SHA-256 mismatch: expected {exp}, got {actual_sha256}"
            ));
        }
    }
    if let Some(exp) = expected.sha512 {
        if !actual_sha512.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "SHA-512 mismatch: expected {exp}, got {actual_sha512}"
            ));
        }
    }

    let (strip_components, root_files) = inspect_archive_layout(bytes)?;
    let blake3 = Digest::of(bytes);

    Ok(VerifiedArchive {
        download_url: None,
        blake3,
        sha256: Some(actual_sha256),
        sha512: expected.sha512.map(|_| actual_sha512),
        strip_components,
        size_bytes: bytes.len() as u64,
        root_files,
        root_files_checked: true,
    })
}

/// Inspect archive magic and entries to verify format and compute `strip_components`.
pub fn detect_strip_components(bytes: &[u8]) -> Result<u32, String> {
    inspect_archive_layout(bytes).map(|(strip, _)| strip)
}

/// Inspect archive magic and entries to compute `strip_components`
/// and collect build-system marker files at the stripped root.
pub fn inspect_archive_layout(bytes: &[u8]) -> Result<(u32, BTreeSet<String>), String> {
    if bytes.len() < 4 {
        return Err("archive too small".into());
    }
    let (top_entries, depth1_files) = match bytes {
        [0x1f, 0x8b, ..] => inspect_tar(MultiGzDecoder::new(bytes))?,
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => {
            let stream = Stream::new_stream_decoder(128 * 1024 * 1024, CONCATENATED)
                .map_err(|e| format!("open xz archive: {e}"))?;
            inspect_tar(XzDecoder::new_stream(bytes, stream))?
        }
        [b'B', b'Z', b'h', ..] => inspect_tar(MultiBzDecoder::new(bytes))?,
        [0x28, 0xb5, 0x2f, 0xfd, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => {
            let mut decoder = zstd::stream::read::Decoder::with_buffer(bytes)
                .map_err(|e| format!("open zstd archive: {e}"))?;
            decoder
                .window_log_max(27)
                .map_err(|e| format!("limit zstd archive: {e}"))?;
            inspect_tar(decoder)?
        }
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => inspect_zip(bytes)?,
        _ => {
            return Err(
                "unsupported archive format (expected .tar.gz/.tgz, .tar.xz, .tar.bz2, .tar.zst or .zip)".into(),
            );
        }
    };

    if top_entries.is_empty() {
        return Err("archive contains no entries".into());
    }
    if top_entries.len() == 1 {
        let only = top_entries.iter().next().expect("nonempty");
        if only.1 {
            return Ok((1, depth1_files));
        }
    }
    let depth0_files = top_entries
        .into_iter()
        .filter(|(_, is_dir)| !*is_dir)
        .map(|(name, _)| name)
        .filter(|n| is_build_marker(n))
        .collect();
    Ok((0, depth0_files))
}

fn is_build_marker(name: &str) -> bool {
    matches!(name, "CMakeLists.txt" | "meson.build" | "configure")
}

type ArchiveLayout = (BTreeSet<(String, bool)>, BTreeSet<String>);

fn inspect_tar(source: impl Read) -> Result<ArchiveLayout, String> {
    inspect_tar_with_limit(source, dorn_core::MAX_EXPANDED_SOURCE_BYTES)
}

fn inspect_tar_with_limit(source: impl Read, limit: u64) -> Result<ArchiveLayout, String> {
    let mut archive = Archive::new(source.take(limit + 1));
    let mut tops = BTreeSet::new();
    let mut depth1 = BTreeSet::new();
    let entries = archive
        .entries()
        .map_err(|e| format!("invalid tar archive: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("corrupt tar entry: {e}"))?;
        let path = entry.path().map_err(|e| format!("invalid tar path: {e}"))?;
        let path_str = path.to_string_lossy();
        let trimmed = path_str.trim_start_matches("./").trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        let mut parts = trimmed.split('/');
        let first = parts.next().unwrap_or("");
        if first.is_empty() || first == "." || first == "pax_global_header" {
            continue;
        }
        let second = parts.next();
        let third = parts.next();
        let is_entry_dir = entry.header().entry_type().is_dir();
        let is_dir = second.is_some() || is_entry_dir;
        tops.insert((first.to_owned(), is_dir));
        if let Some(f) = second {
            if third.is_none() && !is_entry_dir && is_build_marker(f) {
                depth1.insert(f.to_owned());
            }
        }
    }
    let mut source = archive.into_inner();
    io::copy(&mut source, &mut io::sink())
        .map_err(|e| format!("invalid compressed tar archive: {e}"))?;
    if source.limit() == 0 {
        return Err(format!(
            "source archive exceeds the {limit}-byte expanded size limit"
        ));
    }
    Ok((tops, depth1))
}

fn inspect_zip(bytes: &[u8]) -> Result<ArchiveLayout, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid ZIP archive: {e}"))?;
    let mut tops = BTreeSet::new();
    let mut depth1 = BTreeSet::new();
    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("corrupt ZIP entry: {e}"))?;
        let is_entry_dir = file.is_dir();
        let name = file.name().trim_start_matches("./").trim_end_matches('/');
        if name.is_empty() || name == "." {
            continue;
        }
        let mut parts = name.split('/');
        let first = parts.next().unwrap_or("");
        if first.is_empty() || first == "." {
            continue;
        }
        let second = parts.next();
        let third = parts.next();
        let is_dir = second.is_some() || is_entry_dir;
        tops.insert((first.to_owned(), is_dir));
        if let Some(f) = second {
            if third.is_none() && !is_entry_dir && is_build_marker(f) {
                depth1.insert(f.to_owned());
            }
        }
    }
    Ok((tops, depth1))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Check if a URL path has an archive extension supported by Dorn staging.
pub fn has_supported_archive_ext(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let lower = path.to_ascii_lowercase();
    archive_stem(lower.strip_suffix("/download").unwrap_or(&lower)).is_some()
}

pub(crate) fn archive_stem(filename: &str) -> Option<&str> {
    [".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar.zst", ".zip"]
        .into_iter()
        .find_map(|suffix| {
            let (stem, ext) =
                filename.split_at_checked(filename.len().checked_sub(suffix.len())?)?;
            ext.eq_ignore_ascii_case(suffix).then_some(stem)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_agent_refuses_private_destinations_before_connecting() {
        for host in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "[::]",
            "[::1]",
            "[fc00::1]",
            "[fe80::1]",
            "[::ffff:127.0.0.1]",
        ] {
            let error = archive_agent()
                .get(format!("https://{host}/archive.tar.gz"))
                .call()
                .unwrap_err();
            assert!(
                error.to_string().contains("private destination"),
                "{host}: {error}"
            );
        }
        for public in ["1.1.1.1", "2606:4700:4700::1111", "::ffff:1.1.1.1"] {
            assert!(!private_destination(public.parse().unwrap()));
        }
    }
    use flate2::{Compression, write::GzEncoder};

    fn make_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (path, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn verifies_tar_gz_and_detects_strip_components() {
        let nested = make_tar_gz(&[("pkg-1.0/CMakeLists.txt", b"project(pkg)\n")]);
        let sha = hex_lower(&Sha256::digest(&nested));
        let verified = verify_archive_bytes(&nested, Some(&sha), None).unwrap();
        assert_eq!(verified.strip_components, 1);
        assert_eq!(verified.sha256.as_deref(), Some(sha.as_str()));

        let flat = make_tar_gz(&[("CMakeLists.txt", b"project(pkg)\n"), ("src.c", b"")]);
        let sha2 = hex_lower(&Sha256::digest(&flat));
        let verified2 = verify_archive_bytes(&flat, Some(&sha2), None).unwrap();
        assert_eq!(verified2.strip_components, 0);
    }

    #[test]
    fn rejects_checksum_mismatch_and_unsupported_format() {
        let nested = make_tar_gz(&[("pkg-1.0/a.c", b"int x;")]);
        let err = verify_archive_bytes(&nested, Some(&"0".repeat(64)), None).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"));

        let unsupported = b"archive";
        let sha = hex_lower(&Sha256::digest(unsupported));
        let err = verify_archive_bytes(unsupported, Some(&sha), None).unwrap_err();
        assert!(err.contains("unsupported archive format"));
    }

    #[test]
    fn verifies_tar_xz_against_the_upstream_archive_hash() {
        let gzip = make_tar_gz(&[("pkg-1.0/CMakeLists.txt", b"project(pkg)\n")]);
        let mut xz = liblzma::write::XzEncoder::new(Vec::new(), 1);
        io::copy(&mut MultiGzDecoder::new(gzip.as_slice()), &mut xz).unwrap();
        let bytes = xz.finish().unwrap();
        let sha = hex_lower(&Sha256::digest(&bytes));
        let verified = verify_archive_bytes(&bytes, Some(&sha), None).unwrap();
        assert_eq!(verified.strip_components, 1);
        assert!(verified.root_files.contains("CMakeLists.txt"));
        assert!(has_supported_archive_ext(
            "https://example.org/pkg.orig.tar.xz"
        ));
        let other_sha = hex_lower(&Sha256::digest(&gzip));
        let err = verify_archive_bytes(&bytes, Some(&other_sha), None).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"));
    }

    #[test]
    fn checks_legacy_sha1_and_computes_strong_pins() {
        let bytes = make_tar_gz(&[("pkg/CMakeLists.txt", b"project(pkg)\n")]);
        let sha1 = hex_lower(&Sha1::digest(&bytes));
        let expected = ExpectedHashes {
            sha1: Some(&sha1),
            sha256: None,
            sha512: None,
            allow_unpinned: false,
        };
        let pinned = verify_hashes(&bytes, expected).unwrap();
        assert_eq!(pinned.blake3, Digest::of(&bytes));
        assert_eq!(pinned.sha256, Some(hex_lower(&Sha256::digest(&bytes))));
        let mismatch = ExpectedHashes {
            sha1: Some("wrong"),
            ..expected
        };
        assert!(
            verify_hashes(&bytes, mismatch)
                .unwrap_err()
                .contains("SHA-1 mismatch")
        );
        let unpinned = ExpectedHashes {
            sha1: None,
            ..expected
        };
        assert!(verify_hashes(&bytes, unpinned).is_err());
        assert_eq!(
            verify_hashes(
                &bytes,
                ExpectedHashes {
                    allow_unpinned: true,
                    ..unpinned
                }
            )
            .unwrap(),
            pinned
        );
    }

    #[test]
    fn bounds_expanded_tar_inspection() {
        let bytes = make_tar_gz(&[("pkg/CMakeLists.txt", b"project(pkg)\n")]);
        let reader = || MultiGzDecoder::new(bytes.as_slice());
        let len = io::copy(&mut reader(), &mut io::sink()).unwrap();
        assert!(inspect_tar_with_limit(reader(), len).is_ok());
        assert!(
            inspect_tar_with_limit(reader(), len - 1)
                .unwrap_err()
                .contains("expanded size limit")
        );
    }

    #[test]
    fn verifies_fallback_archive_against_the_same_pin() {
        let bytes = make_tar_gz(&[("pkg/CMakeLists.txt", b"project(pkg)\n")]);
        let sha256 = hex_lower(&Sha256::digest(&bytes));
        let expected = ExpectedHashes {
            sha1: None,
            sha256: Some(&sha256),
            sha512: None,
            allow_unpinned: false,
        };
        let primary = "https://example.org/v1.2.3.tar.gz";
        let fallback = "https://example.org/1.2.3.tar.gz";
        let verified = verify_with_fallback(primary, Some(fallback), expected, |url| {
            Ok(if url == fallback {
                bytes.clone()
            } else {
                Vec::new()
            })
        })
        .unwrap();
        assert_eq!(verified.download_url.as_deref(), Some(fallback));
        assert!(
            verify_with_fallback(primary, Some(fallback), expected, |_| Ok(Vec::new())).is_err()
        );
    }

    #[test]
    fn upgrades_http_only_when_the_original_pin_matches() {
        let bytes = make_tar_gz(&[("pkg/CMakeLists.txt", b"project(pkg)\n")]);
        let sha256 = hex_lower(&Sha256::digest(&bytes));
        let expected = ExpectedHashes {
            sha1: None,
            sha256: Some(&sha256),
            sha512: None,
            allow_unpinned: false,
        };
        let url = "http://ftp.gnu.org/gnu/pkg/pkg.tar.gz";
        let mut attempts = Vec::new();
        let archive = verify_download(url, expected, |location| {
            attempts.push(location.to_owned());
            Ok(if attempts.len() == 1 {
                b"not the archive".to_vec()
            } else {
                bytes.clone()
            })
        })
        .unwrap();
        assert_eq!(
            attempts,
            [
                "https://ftp.gnu.org/gnu/pkg/pkg.tar.gz",
                "https://ftpmirror.gnu.org/pkg/pkg.tar.gz"
            ]
        );
        assert_eq!(archive.download_url.as_deref(), Some(attempts[1].as_str()));
        assert!(
            verify_download(
                url,
                ExpectedHashes {
                    sha256: None,
                    allow_unpinned: true,
                    ..expected
                },
                |_| panic!("unpinned HTTP must not be fetched")
            )
            .is_err()
        );
    }

    #[test]
    fn inspects_bzip2_and_zstd_tar_archives() {
        let gzip = make_tar_gz(&[("pkg/CMakeLists.txt", b"project(pkg)\n")]);
        let mut bzip = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        io::copy(&mut MultiGzDecoder::new(gzip.as_slice()), &mut bzip).unwrap();
        let zstd = zstd::stream::encode_all(MultiGzDecoder::new(gzip.as_slice()), 1).unwrap();
        let mut pzstd = vec![0x50, 0x2a, 0x4d, 0x18, 4, 0, 0, 0];
        pzstd.extend_from_slice(&(zstd.len() as u32).to_le_bytes());
        pzstd.extend_from_slice(&zstd);
        for archive in [bzip.finish().unwrap(), zstd, pzstd] {
            assert_eq!(
                inspect_archive_layout(&archive).unwrap(),
                (1, BTreeSet::from(["CMakeLists.txt".to_owned()]))
            );
        }
    }
}
