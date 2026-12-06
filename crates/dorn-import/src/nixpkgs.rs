//! Read the published Nix channel package catalog without evaluating Nix.

use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

use serde::Deserialize;

use crate::model::{Ecosystem, QuarantineEntry, RawCandidate};

#[derive(Deserialize)]
struct Catalog {
    packages: BTreeMap<String, Package>,
}

#[derive(Deserialize)]
struct Package {
    version: String,
}

pub fn scan_nixpkgs(
    root: &Path,
    _upstream_url: &str,
    _upstream_revision: &str,
    _candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let path = root.join("packages.json");
    let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let catalog: Catalog = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| format!("parse {}: {e}", path.display()))?;
    for (attribute, package) in catalog.packages {
        quarantine.push(QuarantineEntry {
            ecosystem: Ecosystem::Nixpkgs,
            upstream_ref: format!("packages.json#{attribute}"),
            upstream_name: attribute,
            version: Some(package.version),
            category: "missing_source".into(),
            reason:
                "Nix channel catalog does not export an upstream archive URL or a flat archive hash"
                    .into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_metadata_is_not_a_source_pin() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("packages.json"),
            include_str!("../tests/fixtures/a2-nixpkgs.json"),
        )
        .unwrap();
        let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
        scan_nixpkgs(root.path(), "", "", &mut candidates, &mut quarantine).unwrap();
        assert!(candidates.is_empty());
        assert_eq!(quarantine[0].upstream_name, "tiny");
        assert_eq!(quarantine[0].category, "missing_source");
    }
}
