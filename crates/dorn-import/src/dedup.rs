//! Cross-ecosystem canonical naming, deduplication, faithfulness scoring, and provenance recording.

use std::collections::{BTreeMap, BTreeSet};

use dorn_core::PackageName;
use serde::{Deserialize, Serialize};

use crate::model::{Ecosystem, RawCandidate, github_slug, sanitize_segment};

/// Full provenance record for a canonical package, written under `import/provenance/<name>.json`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PackageProvenance {
    pub name: String,
    pub versions: BTreeMap<String, VersionProvenance>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct VersionProvenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar_dir: Option<String>,
    pub selected_ecosystem: Ecosystem,
    pub selected_ref: String,
    pub selection_reason: String,
    pub candidates: Vec<CandidateProvenance>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CandidateProvenance {
    pub ecosystem: Ecosystem,
    pub upstream_name: String,
    pub upstream_url: String,
    pub upstream_ref: String,
    pub upstream_revision: String,
    pub backend: String,
    pub faithfulness: u32,
}

/// Resolves upstream ecosystem names to canonical Dorn `PackageName`s.
pub struct Canonicalizer {
    explicit: BTreeMap<String, PackageName>,
    slug_to_name: BTreeMap<String, PackageName>,
    upstream_to_name: BTreeMap<(Ecosystem, String), PackageName>,
}

impl Canonicalizer {
    /// Build a canonicalizer from explicit config mappings (`"ecosystem:name" -> "canonical"` or `"name" -> "canonical"`)
    /// plus automatic GitHub `owner/repo` slug grouping across all candidates.
    pub fn build(
        explicit_map: &BTreeMap<String, String>,
        candidates: &[RawCandidate],
    ) -> Result<Self, String> {
        let mut explicit = BTreeMap::new();
        for (k, v) in explicit_map {
            let pkg: PackageName = v
                .parse()
                .map_err(|e| format!("invalid canonical package name {v:?} for {k:?}: {e}"))?;
            explicit.insert(k.clone(), pkg);
        }

        // First pass: collect GitHub slugs from candidates in ecosystem preference order
        // (Vcpkg -> Conan -> Wrapdb -> Xmake -> Spack) so the most standard name wins each slug.
        let mut sorted_indices: Vec<usize> = (0..candidates.len()).collect();
        sorted_indices.sort_by_key(|&i| (candidates[i].ecosystem, &candidates[i].upstream_name));

        let mut slug_to_name: BTreeMap<String, PackageName> = BTreeMap::new();
        let mut upstream_to_name: BTreeMap<(Ecosystem, String), PackageName> = BTreeMap::new();

        let alias_for = |candidate: &RawCandidate| {
            explicit
                .get(&format!(
                    "{}:{}",
                    candidate.ecosystem.as_str(),
                    candidate.upstream_name
                ))
                .or_else(|| explicit.get(&candidate.upstream_name))
                .cloned()
        };
        let mut project_to_name = BTreeMap::new();
        for &i in &sorted_indices {
            let candidate = &candidates[i];
            if let (Some(project), Some(alias)) =
                (&candidate.repology_project, alias_for(candidate))
            {
                project_to_name.entry(project).or_insert(alias);
            }
        }

        for &i in &sorted_indices {
            let c = &candidates[i];
            let slug = c
                .repo_url
                .as_deref()
                .and_then(github_slug)
                .or_else(|| c.homepage.as_deref().and_then(github_slug))
                .or_else(|| github_slug(&c.source_url));

            let named = alias_for(c).or_else(|| {
                let project = c.repology_project.as_ref()?;
                project_to_name.get(project).cloned().or_else(|| {
                    let name = sanitize_segment(&project.replace([':', '/'], "-"))
                        .or_else(|| sanitize_segment(&c.upstream_name))?
                        .parse::<PackageName>()
                        .ok()?;
                    project_to_name.insert(project, name.clone());
                    Some(name)
                })
            });
            let chosen = if let Some(name) = named {
                if let Some(ref s) = slug {
                    slug_to_name
                        .entry(s.clone())
                        .or_insert_with(|| name.clone());
                }
                Some(name)
            } else if let Some(ref s) = slug {
                if let Some(existing) = slug_to_name.get(s) {
                    Some(existing.clone())
                } else if let Some(sanitized) =
                    sanitize_segment(&c.upstream_name).and_then(|s| s.parse::<PackageName>().ok())
                {
                    slug_to_name.insert(s.clone(), sanitized.clone());
                    Some(sanitized)
                } else {
                    None
                }
            } else {
                sanitize_segment(&c.upstream_name).and_then(|s| s.parse::<PackageName>().ok())
            };

            if let Some(name) = chosen {
                upstream_to_name
                    .entry((c.ecosystem, c.upstream_name.clone()))
                    .or_insert(name);
            }
        }

        Ok(Self {
            explicit,
            slug_to_name,
            upstream_to_name,
        })
    }

    pub fn resolve(&self, ecosystem: Ecosystem, upstream_name: &str) -> Option<PackageName> {
        let eco_key = format!("{}:{}", ecosystem.as_str(), upstream_name);
        if let Some(name) = self.explicit.get(&eco_key) {
            return Some(name.clone());
        }
        if let Some(name) = self.explicit.get(upstream_name) {
            return Some(name.clone());
        }
        if let Some(name) = self
            .upstream_to_name
            .get(&(ecosystem, upstream_name.to_owned()))
        {
            return Some(name.clone());
        }
        sanitize_segment(upstream_name).and_then(|s| s.parse::<PackageName>().ok())
    }

    pub fn slug_count(&self) -> usize {
        self.slug_to_name.len()
    }
}

/// Deduplicated winner + provenance for one `(canonical_name, version)`.
pub struct SelectedCandidate {
    pub canonical_name: PackageName,
    pub winner: RawCandidate,
    pub provenance: VersionProvenance,
    pub was_deduplicated: bool,
}

/// Deduplicate candidates by `(canonical_name, version)`, choosing the highest-faithfulness recipe
/// and recording all provenances and selection rationale.
pub fn deduplicate(
    candidates: Vec<RawCandidate>,
    canonicalizer: &Canonicalizer,
    allow: &BTreeSet<String>,
    deny: &BTreeSet<String>,
) -> (Vec<SelectedCandidate>, usize) {
    let mut grouped: BTreeMap<(PackageName, String), Vec<RawCandidate>> = BTreeMap::new();
    let mut skipped_policy = 0usize;

    for c in candidates {
        let eco_key = format!("{}:{}", c.ecosystem.as_str(), c.upstream_name);
        if deny.contains(&eco_key) || deny.contains(&c.upstream_name) {
            skipped_policy += 1;
            continue;
        }
        let Some(canonical) = canonicalizer.resolve(c.ecosystem, &c.upstream_name) else {
            skipped_policy += 1;
            continue;
        };
        let canon_str = canonical.to_string();
        if deny.contains(&canon_str) {
            skipped_policy += 1;
            continue;
        }
        if !allow.is_empty() && !allow.contains(&canon_str) && !allow.contains(&c.upstream_name) {
            skipped_policy += 1;
            continue;
        }
        let ver_str = c.version.to_string();
        grouped.entry((canonical, ver_str)).or_default().push(c);
    }

    let mut selected = Vec::with_capacity(grouped.len());
    for ((canonical_name, _ver_str), mut group) in grouped {
        // Upstream-pinned archives first, then higher faithfulness; break ties by ecosystem preference
        // then deterministic upstream_ref.
        group.sort_by(|a, b| {
            let unpinned = |candidate: &RawCandidate| {
                candidate.sha1.is_none() && candidate.sha256.is_none() && candidate.sha512.is_none()
            };
            unpinned(a)
                .cmp(&unpinned(b))
                .then_with(|| b.faithfulness.cmp(&a.faithfulness))
                .then_with(|| a.ecosystem.cmp(&b.ecosystem))
                .then_with(|| a.upstream_ref.cmp(&b.upstream_ref))
        });

        let all_provs: Vec<CandidateProvenance> = group
            .iter()
            .map(|c| CandidateProvenance {
                ecosystem: c.ecosystem,
                upstream_name: c.upstream_name.clone(),
                upstream_url: c.upstream_url.clone(),
                upstream_ref: c.upstream_ref.clone(),
                upstream_revision: c.upstream_revision.clone(),
                backend: c.backend.as_str().to_owned(),
                faithfulness: c.faithfulness,
            })
            .collect();

        let was_deduplicated = group.len() > 1;
        let winner = group.remove(0);
        let selection_reason = if was_deduplicated {
            let others: Vec<String> = all_provs[1..]
                .iter()
                .map(|p| format!("{} (score {})", p.ecosystem.as_str(), p.faithfulness))
                .collect();
            format!(
                "selected {} (score {}, backend {}, {}) over {}",
                winner.ecosystem.as_str(),
                winner.faithfulness,
                winner.backend.as_str(),
                if winner.sha1.is_some() || winner.sha256.is_some() || winner.sha512.is_some() {
                    "upstream pin"
                } else {
                    "computed pin"
                },
                others.join(", ")
            )
        } else {
            format!(
                "sole verified candidate from {} (score {}, backend {})",
                winner.ecosystem.as_str(),
                winner.faithfulness,
                winner.backend.as_str()
            )
        };

        let provenance = VersionProvenance {
            hash_origin: (winner.sha256.is_none() && winner.sha512.is_none()).then(|| {
                if winner.sha1.is_some() {
                    "upstream_sha1"
                } else {
                    "computed"
                }
                .to_owned()
            }),
            sidecar_dir: (!winner.patches.is_empty())
                .then(|| dorn_index::release_dir(&canonical_name, &winner.version)),
            selected_ecosystem: winner.ecosystem,
            selected_ref: winner.upstream_ref.clone(),
            selection_reason,
            candidates: all_provs,
        };

        selected.push(SelectedCandidate {
            canonical_name,
            winner,
            provenance,
            was_deduplicated,
        });
    }

    (selected, skipped_policy)
}
