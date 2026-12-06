use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{IMPORTER_VERSION, model::RawCandidate};

pub const DEFAULT_BUDGET: u32 = 20;
const TTL: u64 = 7 * 24 * 60 * 60;

pub struct Options {
    pub cache_path: PathBuf,
    pub budget: u32,
    pub offline: bool,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    checked_at: u64,
    license: Option<String>,
}

fn lookup(source: &str) -> Option<Url> {
    let source = Url::parse(source).ok()?;
    if source.scheme() != "https" || source.host_str()? != "github.com" {
        return None;
    }
    let segments: Vec<_> = source.path_segments()?.collect();
    let [owner, repo, rest @ ..] = segments.as_slice() else {
        return None;
    };
    if [owner, repo].into_iter().any(|s| {
        s.is_empty()
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return None;
    }
    let (tag, explicit_tag) = match rest {
        ["archive", "refs", "tags", file] => (archive_ref(file)?, true),
        ["archive", file] => (archive_ref(file)?, false),
        ["releases", "download", tag, _] => (*tag, true),
        _ => return None,
    };
    let tag = percent_encoding::percent_decode_str(tag)
        .decode_utf8()
        .ok()?;
    if tag.is_empty() || tag.chars().any(char::is_control) {
        return None;
    }
    let git_ref = if explicit_tag {
        format!("refs/tags/{tag}")
    } else if tag.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || tag
            .strip_prefix('v')
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
        || (tag.len() == 40 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        tag.into_owned()
    } else {
        return None;
    };
    let mut api = Url::parse("https://api.github.com").expect("valid GitHub origin");
    api.path_segments_mut()
        .ok()?
        .extend(["repos", owner, repo, "license"]);
    api.query_pairs_mut().append_pair("ref", &git_ref);
    Some(api)
}

fn archive_ref(file: &str) -> Option<&str> {
    file.strip_suffix(".tar.gz")
        .or_else(|| file.strip_suffix(".zip"))
}

#[derive(Deserialize)]
struct LicenseResponse {
    license: Option<DetectedLicense>,
}

#[derive(Deserialize)]
struct DetectedLicense {
    spdx_id: Option<String>,
}

pub(crate) fn enrich<'a>(
    candidates: impl IntoIterator<Item = &'a mut RawCandidate>,
    options: &Options,
) -> Result<u32, String> {
    let mut cache: BTreeMap<String, Entry> = match fs::read(&options.cache_path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("GitHub license cache: {e}"))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(format!("read GitHub license cache: {e}")),
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .new_agent();
    let token = std::env::var("GITHUB_TOKEN").ok().filter(|s| !s.is_empty());
    let mut requests = 0;
    let mut spent = BTreeSet::new();
    let mut blocked = false;
    let mut dirty = false;
    for candidate in candidates.into_iter().filter(|c| c.license.is_empty()) {
        let Some(url) = lookup(&candidate.source_url) else {
            continue;
        };
        let fresh = cache
            .get(url.as_str())
            .filter(|e| now.saturating_sub(e.checked_at) < TTL);
        if let Some(entry) = fresh {
            if let Some(license) = &entry.license {
                candidate.license.clone_from(license);
            }
            continue;
        }
        if options.offline || blocked || requests >= options.budget || !spent.insert(url.clone()) {
            continue;
        }
        requests += 1;
        let mut request = agent
            .get(url.as_str())
            .header("User-Agent", format!("dorn-import/{IMPORTER_VERSION}"))
            .header("Accept", "application/vnd.github+json");
        if let Some(token) = &token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let Ok(mut response) = request.call() else {
            continue;
        };
        let license = match response.status().as_u16() {
            200 => {
                let Ok(body) = response
                    .body_mut()
                    .with_config()
                    .limit(512 * 1024)
                    .read_to_string()
                else {
                    continue;
                };
                let Ok(detected) = serde_json::from_str::<LicenseResponse>(&body) else {
                    continue;
                };
                detected
                    .license
                    .and_then(|l| l.spdx_id)
                    .filter(|id| spdx::license_id(id).is_some())
            }
            404 => None,
            401 | 403 | 429 => {
                eprintln!(
                    "[dorn-import] GitHub license lookup stopped (HTTP {})",
                    response.status().as_u16()
                );
                blocked = true;
                continue;
            }
            _ => continue,
        };
        if let Some(license) = &license {
            candidate.license.clone_from(license);
        }
        cache.insert(
            url.to_string(),
            Entry {
                checked_at: now,
                license,
            },
        );
        dirty = true;
    }
    if dirty {
        let bytes =
            serde_json::to_vec(&cache).map_err(|e| format!("encode GitHub license cache: {e}"))?;
        if let Some(parent) = options.cache_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create GitHub license cache directory: {e}"))?;
        }
        fs::write(&options.cache_path, bytes)
            .map_err(|e| format!("write GitHub license cache: {e}"))?;
    }
    Ok(requests)
}
