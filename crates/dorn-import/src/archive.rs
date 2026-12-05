//! Archive verification, BLAKE3 pinning, strip_components detection, and persistent caching.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};

use dorn_core::Digest;
use flate2::read::MultiGzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256, Sha512};
use tar::Archive;
use zip::ZipArchive;

/// Verified properties of a remote source archive.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct VerifiedArchive {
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

/// Download an archive over HTTPS, verify expected SHA-256 and/or SHA-512,
/// compute BLAKE3 and both SHA digests, validate archive format (gzip tar or ZIP),
/// and determine `strip_components`.
pub fn fetch_and_verify(
    url: &str,
    expected_sha256: Option<&str>,
    expected_sha512: Option<&str>,
) -> Result<VerifiedArchive, String> {
    if expected_sha256.is_none() && expected_sha512.is_none() {
        return Err("missing upstream SHA-256 or SHA-512 pin".into());
    }
    if !url.starts_with("https://") {
        return Err(format!("non-HTTPS source URL: {url}"));
    }

    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_body(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(45)))
        .build()
        .new_agent();

    let mut last_err = String::new();
    let mut raw_bytes = None;
    for attempt in 0..2 {
        match agent.get(url).call() {
            Ok(resp) => {
                let mut buf = Vec::new();
                // Cap single archive read at 256 MiB to prevent runaway memory usage.
                match resp
                    .into_body()
                    .into_reader()
                    .take(256 * 1024 * 1024)
                    .read_to_end(&mut buf)
                {
                    Ok(_) => {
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

    let bytes = raw_bytes.ok_or_else(|| format!("{url}: {last_err}"))?;
    verify_archive_bytes(&bytes, expected_sha256, expected_sha512)
}

/// Verify raw archive bytes in memory (used by both live fetches and offline tests).
pub fn verify_archive_bytes(
    bytes: &[u8],
    expected_sha256: Option<&str>,
    expected_sha512: Option<&str>,
) -> Result<VerifiedArchive, String> {
    if expected_sha256.is_none() && expected_sha512.is_none() {
        return Err("missing upstream SHA-256 or SHA-512 pin".into());
    }

    let actual_sha256 = hex_lower(&Sha256::digest(bytes));
    let actual_sha512 = hex_lower(&Sha512::digest(bytes));

    if let Some(exp) = expected_sha256 {
        if !actual_sha256.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "SHA-256 mismatch: expected {exp}, got {actual_sha256}"
            ));
        }
    }
    if let Some(exp) = expected_sha512 {
        if !actual_sha512.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "SHA-512 mismatch: expected {exp}, got {actual_sha512}"
            ));
        }
    }

    let (strip_components, root_files) = inspect_archive_layout(bytes)?;
    let blake3 = Digest::of(bytes);

    Ok(VerifiedArchive {
        blake3,
        sha256: Some(actual_sha256),
        sha512: expected_sha512.map(|_| actual_sha512),
        strip_components,
        size_bytes: bytes.len() as u64,
        root_files,
        root_files_checked: true,
    })
}

/// Inspect gzip tar or ZIP archive magic and entries to verify format and compute `strip_components`.
pub fn detect_strip_components(bytes: &[u8]) -> Result<u32, String> {
    inspect_archive_layout(bytes).map(|(strip, _)| strip)
}

/// Inspect gzip tar or ZIP archive magic and entries to compute `strip_components`
/// and collect build-system marker files at the stripped root.
pub fn inspect_archive_layout(bytes: &[u8]) -> Result<(u32, BTreeSet<String>), String> {
    if bytes.len() < 4 {
        return Err("archive too small".into());
    }
    let (top_entries, depth1_files) = match &bytes[..4] {
        [0x1f, 0x8b, ..] => inspect_tar_gz(bytes)?,
        b"PK\x03\x04" | b"PK\x05\x06" => inspect_zip(bytes)?,
        _ => {
            return Err(
                "unsupported archive format (Dorn stages .tar.gz/.tgz and .zip only)".into(),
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

fn inspect_tar_gz(bytes: &[u8]) -> Result<ArchiveLayout, String> {
    let decoder = MultiGzDecoder::new(Cursor::new(bytes));
    let mut archive = Archive::new(decoder);
    let mut tops = BTreeSet::new();
    let mut depth1 = BTreeSet::new();
    let entries = archive
        .entries()
        .map_err(|e| format!("invalid tar.gz archive: {e}"))?;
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
    lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".zip")
        // GitHub archive URLs like /archive/refs/tags/v1.0.tar.gz already end in .tar.gz;
        // SourceForge download URLs end with /download after .tar.gz.
        || lower.ends_with(".tar.gz/download")
        || lower.ends_with(".tgz/download")
        || lower.ends_with(".zip/download")
}

#[cfg(test)]
mod tests {
    use super::*;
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

        let xz_fake = b"\xfd7zXZ\x00dummy";
        let sha = hex_lower(&Sha256::digest(xz_fake));
        let err = verify_archive_bytes(xz_fake, Some(&sha), None).unwrap_err();
        assert!(err.contains("unsupported archive format"));
    }
}
