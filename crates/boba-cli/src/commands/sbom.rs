use std::{collections::BTreeMap, io::Write, path::Path};

use boba_core::{SourceId, Target};
use boba_lockfile::LockedPackage;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use url::Url;

use crate::Error;

const PURL_ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode(value: &str) -> String {
    utf8_percent_encode(value, PURL_ENCODE).to_string()
}

fn github(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("github.com") {
        return None;
    }
    let mut parts = url.path_segments()?;
    let owner = parts.next()?.to_ascii_lowercase();
    let repo = parts.next()?.trim_end_matches(".git").to_ascii_lowercase();
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("{}/{}", encode(&owner), encode(&repo)))
}

fn component(package: &LockedPackage, id: &str) -> Value {
    let (group, name) = (package.name.namespace().unwrap_or(""), package.name.leaf());
    let generic = || {
        let path = package
            .name
            .to_string()
            .split('/')
            .map(encode)
            .collect::<Vec<_>>()
            .join("/");
        let mut purl = format!(
            "pkg:generic/{path}@{}",
            encode(&package.version.to_string())
        );
        if let Some(url) = &package.download_url {
            purl.push_str(&format!("?download_url={}", encode(url)));
        } else if let SourceId::Registry { url, .. } = &package.source {
            purl.push_str(&format!("?repository_url={}", encode(url)));
        }
        purl
    };
    let purl = match &package.source {
        SourceId::Git { url, rev } => github(url)
            .map(|path| format!("pkg:github/{path}@{}", encode(rev)))
            .unwrap_or_else(|| {
                format!("{}?vcs_url={}", generic(), encode(&format!("{url}@{rev}")))
            }),
        _ => generic(),
    };
    let mut value = json!({
        "type": if matches!(package.source, SourceId::Path(_)) { "application" } else { "library" },
        "bom-ref": id, "name": name, "version": package.version.to_string(), "purl": purl
    });
    if !group.is_empty() {
        value["group"] = json!(group);
    }
    if let Some(checksum) = package.checksum {
        let mut hashes = vec![json!({"alg": "BLAKE3", "content": checksum.hex()})];
        if let Some(sha256) = &package.sha256 {
            hashes.push(json!({"alg": "SHA-256", "content": sha256.to_ascii_lowercase()}));
        }
        value["hashes"] = json!(hashes);
    }
    value
}

pub(crate) fn run(manifest: &Path, target: &Target, timestamp: bool) -> Result<(), Error> {
    let lock = super::fetch::read_lock(manifest)?;
    let graph = lock.graph_for(target)?;
    let refs = graph
        .packages
        .iter()
        .map(|p| format!("{}@{} ({})", p.name, p.version, p.source))
        .collect::<Vec<_>>();
    let components = graph
        .packages
        .iter()
        .zip(&refs)
        .map(|(p, id)| component(p, id))
        .collect::<Vec<_>>();
    let mut edges = BTreeMap::new();
    for (from, to) in graph.edges {
        edges.entry(from).or_insert_with(Vec::new).push(&refs[to]);
    }
    let dependencies = refs
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let mut children = edges.remove(&i).unwrap_or_default();
            children.sort_unstable();
            json!({"ref": id, "dependsOn": children})
        })
        .collect::<Vec<_>>();
    let mut bom = json!({
        "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
        "components": components, "dependencies": dependencies,
    });
    if timestamp {
        bom["metadata"] = json!({"timestamp": time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).map_err(|error| Error::RegistryConfig(error.to_string()))?});
    }
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &bom)?;
    writeln!(out).map_err(|source| Error::Io {
        action: "write",
        path: "<stdout>".into(),
        source,
    })?;
    Ok(())
}
