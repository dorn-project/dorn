//! Cached Repology identity and version signals; recipe metadata stays upstream.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
    IMPORTER_VERSION,
    model::{Ecosystem, RawCandidate, parse_semver},
};

pub const DEFAULT_BUDGET: u32 = 30;
const DAILY_BUDGET: usize = 900;
const DAY: u64 = 24 * 60 * 60;
const TTL: u64 = 7 * DAY;
const BASE: &str = "https://repology.org";
const PROJECT_PATH: &str = "/api/v1/project/";

pub struct Options {
    pub cache_dir: PathBuf,
    pub budget: u32,
    pub offline: bool,
}

#[derive(Default)]
pub(crate) struct Stats {
    pub eligible_identities: usize,
    pub requests: u32,
    pub matched: usize,
    pub newer_projects: usize,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Cache {
    requests: Vec<u64>,
    names: BTreeMap<String, BTreeMap<String, Entry<Option<String>>>>,
    versions: BTreeMap<String, Entry<BTreeSet<String>>>,
}

#[derive(Deserialize, Serialize)]
struct Entry<T> {
    checked_at: u64,
    value: T,
}

impl<T> Entry<T> {
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.checked_at) < TTL
    }
}

fn repository(ecosystem: Ecosystem) -> Option<&'static str> {
    Some(match ecosystem {
        Ecosystem::Vcpkg => "vcpkg",
        Ecosystem::Conan => "conancenter",
        Ecosystem::Spack => "spack",
        Ecosystem::Nixpkgs => "nix_unstable",
        Ecosystem::Debian => "debian_unstable",
        Ecosystem::Freebsd => "freebsd",
        Ecosystem::Guix => "gnuguix",
        Ecosystem::Gentoo => "gentoo",
        Ecosystem::Macports => "macports",
        Ecosystem::Homebrew => "homebrew",
        Ecosystem::Msys2 => "msys2_mingw",
        Ecosystem::Pkgsrc => "pkgsrc_current",
        Ecosystem::Openwrt => "openwrt_24_10_x86_64",
        Ecosystem::Alpine => "alpine_edge",
        Ecosystem::Arch => "arch",
        _ => return None,
    })
}

fn lookup_url(repo: &str, name: &str) -> Url {
    let mut url = Url::parse(BASE).expect("valid Repology origin");
    url.set_path("/tools/project-by");
    url.query_pairs_mut().extend_pairs([
        ("repo", repo),
        ("name_type", "srcname"),
        ("name", name),
        ("target_page", "api_v1_project"),
        ("noautoresolve", "1"),
    ]);
    url
}

fn project_name(location: &str) -> Result<String, String> {
    let name = location
        .strip_prefix(PROJECT_PATH)
        .filter(|name| !name.is_empty() && !name.contains(['?', '#']))
        .ok_or_else(|| "unexpected Repology project redirect".to_owned())?;
    percent_encoding::percent_decode_str(name)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|e| format!("invalid Repology project name: {e}"))
}

type Response = ureq::http::Response<ureq::Body>;

struct Client {
    agent: ureq::Agent,
    remaining: u32,
    last: Option<Instant>,
}

impl Client {
    fn get(&mut self, cache: &mut Cache, url: &Url) -> Option<Result<Response, String>> {
        if self.remaining == 0 || cache.requests.len() >= DAILY_BUDGET {
            return None;
        }
        if let Some(last) = self.last {
            std::thread::sleep(Duration::from_secs(1).saturating_sub(last.elapsed()));
        }
        self.last = Some(Instant::now());
        self.remaining -= 1;
        cache.requests.push(unix_time());
        Some(
            self.agent
                .get(url.as_str())
                .header(
                    "User-Agent",
                    format!(
                        "dorn-import/{IMPORTER_VERSION} (+https://github.com/dorn-project/registry)"
                    ),
                )
                .call()
                .map_err(|e| format!("Repology request failed: {e}")),
        )
    }
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn parse_lookup(response: Response) -> Result<Option<String>, String> {
    match response.status().as_u16() {
        302 => response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| "Repology redirect missing Location".to_owned())
            .and_then(project_name)
            .map(Some),
        300 | 404 => Ok(None),
        status => Err(format!("Repology lookup returned HTTP {status}")),
    }
}

#[derive(Deserialize)]
struct VersionSignal {
    version: String,
    status: Option<String>,
}

fn parse_versions(mut response: Response) -> Result<BTreeSet<String>, String> {
    if !response.status().is_success() {
        return Err(format!(
            "Repology project request returned HTTP {}",
            response.status()
        ));
    }
    let text = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("read Repology project: {e}"))?;
    let packages: Vec<VersionSignal> =
        serde_json::from_str(&text).map_err(|e| format!("decode Repology project: {e}"))?;
    Ok(packages
        .into_iter()
        .filter(|package| package.status.as_deref() == Some("newest"))
        .map(|package| package.version)
        .collect())
}

impl Cache {
    pub(crate) fn load(options: &Options) -> Result<Self, String> {
        match fs::read(options.cache_dir.join("repology-v1.json")) {
            Ok(data) => {
                serde_json::from_slice(&data).map_err(|e| format!("decode Repology cache: {e}"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("read Repology cache: {e}")),
        }
    }

    pub(crate) fn apply(&self, candidates: &mut [RawCandidate]) {
        for c in candidates {
            if let Some(entry) = repository(c.ecosystem)
                .and_then(|repo| self.names.get(repo))
                .and_then(|names| names.get(&c.upstream_name))
            {
                c.repology_project.clone_from(&entry.value);
            }
        }
    }
}

type Lookup<'a> = (Reverse<bool>, Reverse<usize>, bool, &'static str, &'a str);

fn pending<'a>(
    candidates: impl IntoIterator<Item = (&'a RawCandidate, bool, usize)>,
    cache: &Cache,
    now: u64,
) -> (usize, Vec<Lookup<'a>>) {
    let mut keys = BTreeMap::new();
    for (c, changed, overlap) in candidates {
        if let Some(repo) = repository(c.ecosystem) {
            let rank = keys
                .entry((repo, c.upstream_name.as_str()))
                .or_insert((false, 0));
            rank.0 |= changed;
            rank.1 = rank.1.max(overlap);
        }
    }
    let count = keys.len();
    let mut pending: Vec<_> = keys
        .into_iter()
        .filter_map(|((repo, name), (changed, overlap))| {
            let cached = cache.names.get(repo).and_then(|names| names.get(name));
            (!cached.is_some_and(|entry| entry.fresh(now))).then_some((
                Reverse(changed),
                Reverse(overlap),
                cached.is_some(),
                repo,
                name,
            ))
        })
        .collect();
    pending.sort_unstable();
    (count, pending)
}

pub(crate) fn enrich(
    candidates: &mut [RawCandidate],
    options: &Options,
    cache: &mut Cache,
    ranks: &[Option<(bool, usize)>],
) -> Result<Stats, String> {
    let now = unix_time();
    cache
        .requests
        .retain(|&time| now.saturating_sub(time) < DAY);
    let requests_before = cache.requests.len();
    let mut client = Client {
        agent: ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .new_agent(),
        remaining: if options.offline { 0 } else { options.budget },
        last: None,
    };

    let (eligible_identities, pending) = pending(
        candidates
            .iter()
            .zip(ranks)
            .filter_map(|(candidate, rank)| {
                rank.map(|(changed, overlap)| (candidate, changed, overlap))
            }),
        cache,
        now,
    );
    eprintln!(
        "[dorn-import] Repology: {eligible_identities} eligible identities, {} due for lookup",
        pending.len()
    );
    for (Reverse(changed), Reverse(overlap), _, repo, name) in pending.iter().take(5) {
        eprintln!(
            "[dorn-import] Repology queue: {repo}/{name} (changed={changed}, ecosystems={overlap})"
        );
    }
    let reserved = client.remaining / 4;
    for (_, _, _, repo, name) in pending {
        if client.remaining <= reserved {
            break;
        }
        match client
            .get(cache, &lookup_url(repo, name))
            .map(|result| result.and_then(parse_lookup))
        {
            Some(Ok(value)) => {
                cache.names.entry(repo.to_owned()).or_default().insert(
                    name.to_owned(),
                    Entry {
                        checked_at: now,
                        value,
                    },
                );
            }
            Some(Err(e)) => {
                eprintln!("[dorn-import] {e}; using cached Repology signals for this run");
                client.remaining = 0;
                break;
            }
            None => break,
        }
    }

    let mut projects: BTreeMap<_, &dorn_core::Version> = BTreeMap::new();
    let mut stats = Stats {
        eligible_identities,
        ..Stats::default()
    };
    cache.apply(candidates);
    for (candidate, rank) in candidates.iter().zip(ranks) {
        if rank.is_none() {
            continue;
        }
        if let Some(project) = &candidate.repology_project {
            stats.matched += 1;
            projects
                .entry(project)
                .and_modify(|version| {
                    if candidate.version > **version {
                        *version = &candidate.version;
                    }
                })
                .or_insert(&candidate.version);
        }
    }
    for (project, known) in projects {
        if !cache
            .versions
            .get(project)
            .is_some_and(|entry| entry.fresh(now))
        {
            let mut url = Url::parse(&format!("{BASE}{PROJECT_PATH}")).expect("valid API endpoint");
            url.path_segments_mut()
                .expect("hierarchical URL")
                .pop_if_empty()
                .push(project);
            match client
                .get(cache, &url)
                .map(|result| result.and_then(parse_versions))
            {
                Some(Ok(value)) => {
                    cache.versions.insert(
                        project.clone(),
                        Entry {
                            checked_at: now,
                            value,
                        },
                    );
                }
                Some(Err(e)) => {
                    eprintln!("[dorn-import] {e}; using cached Repology signals for this run");
                    client.remaining = 0;
                }
                None => {}
            }
        }
        if cache.versions.get(project).is_some_and(|entry| {
            entry
                .value
                .iter()
                .filter_map(|version| parse_semver(version))
                .any(|version| version > *known)
        }) {
            stats.newer_projects += 1;
        }
    }
    stats.requests = (cache.requests.len() - requests_before) as u32;
    if stats.requests != 0 {
        let path = options.cache_dir.join("repology-v1.json");
        fs::create_dir_all(&options.cache_dir)
            .map_err(|e| format!("create Repology cache dir: {e}"))?;
        let data = serde_json::to_vec(cache).map_err(|e| format!("encode Repology cache: {e}"))?;
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, data).map_err(|e| format!("write Repology cache: {e}"))?;
        fs::rename(&temporary, &path).map_err(|e| format!("replace Repology cache: {e}"))?;
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dedup::Canonicalizer;

    fn candidate(ecosystem: Ecosystem, name: &str) -> RawCandidate {
        RawCandidate {
            ecosystem,
            upstream_name: name.into(),
            upstream_url: "https://example.org/feed".into(),
            upstream_ref: name.into(),
            upstream_revision: "sha".into(),
            homepage: None,
            repo_url: None,
            repology_project: None,
            language: None,
            version: "1.0.0".parse().unwrap(),
            license: "MIT".into(),
            source_url: "https://example.org/example.tar.gz".into(),
            source_fallback: None,
            sha256: Some("a".repeat(64)),
            sha512: None,
            sha1: None,
            allow_unpinned: false,
            backend: dorn_index::Backend::Cmake,
            detect_backend: false,
            options: BTreeMap::new(),
            patches: vec![],
            dependencies: vec![],
            features: BTreeMap::new(),
            faithfulness: 50,
        }
    }

    #[test]
    fn offline_resolves_stale_fixtures_and_honors_aliases() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("repology-v1.json"),
            include_str!("../tests/fixtures/repology-v1.json"),
        )
        .unwrap();
        let mut candidates = [
            candidate(Ecosystem::Conan, "demo-cpp"),
            candidate(Ecosystem::Vcpkg, "libdemo"),
            candidate(Ecosystem::Xmake, "untracked"),
        ];
        let options = Options {
            cache_dir: dir.path().into(),
            budget: 30,
            offline: true,
        };
        let mut cache = Cache::load(&options).unwrap();
        cache.apply(&mut candidates);
        assert_eq!(candidates[0].repology_project.as_deref(), Some("demo"));
        let stats = enrich(
            &mut candidates,
            &options,
            &mut cache,
            &[Some((false, 2)); 3],
        )
        .unwrap();
        assert_eq!(
            (stats.requests, stats.matched, stats.newer_projects),
            (0, 2, 1)
        );
        let canonicalizer = Canonicalizer::build(&BTreeMap::new(), &candidates, &[]).unwrap();
        let resolve = |canonicalizer: &Canonicalizer| {
            canonicalizer
                .resolve(Ecosystem::Conan, "demo-cpp")
                .unwrap()
                .to_string()
        };
        assert_eq!(resolve(&canonicalizer), "demo");
        let aliases = BTreeMap::from([("vcpkg:libdemo".into(), "dorn-demo".into())]);
        let canonicalizer = Canonicalizer::build(&aliases, &candidates, &[]).unwrap();
        assert_eq!(resolve(&canonicalizer), "dorn-demo");
        assert_eq!(
            project_name("/api/v1/project/libdemo%3Acpp").unwrap(),
            "libdemo:cpp"
        );
        assert!(project_name("https://example.org/api/v1/project/example").is_err());
    }

    #[test]
    fn orders_expired_changes_before_unchanged_overlaps_and_deduplicates_keys() {
        let changed = candidate(Ecosystem::Vcpkg, "z-changed");
        let overlap = candidate(Ecosystem::Conan, "z-overlap");
        let single = candidate(Ecosystem::Conan, "a-single");
        let fresh = candidate(Ecosystem::Vcpkg, "fresh");
        let cache = Cache {
            names: BTreeMap::from([(
                "vcpkg".into(),
                BTreeMap::from([
                    (
                        "z-changed".into(),
                        Entry {
                            checked_at: 0,
                            value: Some("cached".into()),
                        },
                    ),
                    (
                        "fresh".into(),
                        Entry {
                            checked_at: TTL,
                            value: None,
                        },
                    ),
                ]),
            )]),
            ..Cache::default()
        };
        let (count, queue) = pending(
            [
                (&single, false, 1),
                (&changed, false, 1),
                (&overlap, false, 3),
                (&fresh, true, 4),
                (&changed, true, 1),
            ],
            &cache,
            TTL,
        );
        assert_eq!(count, 4);
        assert_eq!(
            queue
                .into_iter()
                .map(|(_, _, _, repo, name)| (repo, name))
                .collect::<Vec<_>>(),
            [
                ("vcpkg", "z-changed"),
                ("conancenter", "z-overlap"),
                ("conancenter", "a-single")
            ]
        );
    }

    #[test]
    fn budget_and_rolling_cap_prevent_requests_with_pending_identities() {
        let dir = tempfile::tempdir().unwrap();
        let mut candidates = [candidate(Ecosystem::Vcpkg, "demo")];
        for (budget, recent) in [(0, 0), (DEFAULT_BUDGET, DAILY_BUDGET)] {
            let options = Options {
                cache_dir: dir.path().into(),
                budget,
                offline: false,
            };
            let mut cache = Cache {
                requests: vec![unix_time(); recent],
                ..Cache::default()
            };
            let stats = enrich(&mut candidates, &options, &mut cache, &[Some((true, 1))]).unwrap();
            assert_eq!((stats.eligible_identities, stats.requests), (1, 0));
            assert_eq!(cache.requests.len(), recent);
        }
    }

    #[test]
    fn partial_identity_match_merges_candidates_from_the_same_repo() {
        let mut vcpkg = candidate(Ecosystem::Vcpkg, "first");
        let mut conan = candidate(Ecosystem::Conan, "second");
        vcpkg.repo_url = Some("https://github.com/example/demo".into());
        conan.repo_url.clone_from(&vcpkg.repo_url);
        conan.repology_project = Some("demo".into());
        let candidates = vec![vcpkg, conan];
        let names = Canonicalizer::build(&BTreeMap::new(), &candidates, &[]).unwrap();
        let aliases = BTreeMap::from([("vcpkg:first".into(), "aliased-demo".into())]);
        let aliased = Canonicalizer::build(&aliases, &candidates, &[]).unwrap();
        assert_eq!(
            aliased
                .resolve(Ecosystem::Conan, "second")
                .unwrap()
                .to_string(),
            "aliased-demo"
        );
        let (selected, _) =
            crate::dedup::deduplicate(candidates, &names, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].canonical_name.to_string(), "demo");
        assert!(selected[0].was_deduplicated);
    }

    #[test]
    fn upstream_pin_outweighs_the_higher_scoring_computed_candidate() {
        let pinned = candidate(Ecosystem::Spack, "demo");
        let mut computed = candidate(Ecosystem::Vcpkg, "demo");
        computed.sha256 = None;
        computed.allow_unpinned = true;
        computed.faithfulness = 100;
        let candidates = vec![computed.clone(), pinned];
        let canonicalizer = Canonicalizer::build(&BTreeMap::new(), &candidates, &[]).unwrap();
        let (selection, _) = crate::dedup::deduplicate(
            candidates,
            &canonicalizer,
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(selection[0].winner.ecosystem, Ecosystem::Spack);
        let (selection, _) = crate::dedup::deduplicate(
            vec![computed],
            &canonicalizer,
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(
            selection[0].provenance.hash_origin.as_deref(),
            Some("computed")
        );
    }
}
