use std::{collections::BTreeSet, fs, path::PathBuf, process::ExitCode};

use clap::{Args, Parser, Subcommand};
use dorn_import::{
    ImportConfig, RunOptions, github_license, repology, run_import, validate_registry_dir,
};

#[derive(Parser)]
#[command(
    name = "dorn-import",
    about = "Automated multi-ecosystem importer, validator, and deduplicator for Dorn Git registry v1"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import, deduplicate, verify, and emit Git registry package shards and reports.
    Run(Box<RunArgs>),
    /// Validate every Git registry package shard and sidecar in a registry directory.
    Validate {
        /// Target Dorn Git registry directory.
        #[arg(long)]
        registry: PathBuf,
    },
}

#[derive(Args)]
struct RunArgs {
    /// Path to import TOML configuration file.
    #[arg(long)]
    config: PathBuf,
    /// Config of materialized previous revisions; only process changed candidates.
    #[arg(long)]
    baseline_config: Option<PathBuf>,
    /// Keep unchanged candidates; use the baseline only for Repology priority.
    #[arg(long, requires_all = ["baseline_config", "repology_cache"])]
    full_reconciliation: bool,
    /// Target Dorn Git registry directory.
    #[arg(long)]
    output: PathBuf,
    /// Optional persistent archive verification cache JSON.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Enable Repology enrichment using a JSON cache in this directory.
    #[arg(long)]
    repology_cache: Option<PathBuf>,
    /// Maximum Repology HTTP requests for this run, including project lookups.
    #[arg(long, default_value_t = repology::DEFAULT_BUDGET)]
    repology_budget: u32,
    /// Read Repology signals only from cache.
    #[arg(long, requires = "repology_cache")]
    repology_offline: bool,
    /// Fill missing licenses using GitHub at the source archive ref, with a persistent cache.
    #[arg(long)]
    github_license_cache: Option<PathBuf>,
    /// Maximum GitHub license requests per run; uses GITHUB_TOKEN if available.
    #[arg(long, default_value_t = github_license::DEFAULT_BUDGET)]
    github_license_budget: u32,
    /// Skip all network fetching (only use pre-populated caches).
    #[arg(long)]
    offline: bool,
    /// Parallel archive download/verification threads.
    #[arg(long, default_value_t = 8)]
    jobs: usize,
    /// Optional cap on number of packages to emit.
    #[arg(long)]
    limit: Option<usize>,
    /// Comma-separated canonical package names to import.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Emit `packages/<name>/index.json` authoring inputs only (skip `git-index/v1/packages/`).
    #[arg(long)]
    authoring_only: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Run(args) => {
            let RunArgs {
                config,
                baseline_config,
                full_reconciliation,
                output,
                cache,
                repology_cache,
                repology_budget,
                repology_offline,
                github_license_cache,
                github_license_budget,
                offline,
                jobs,
                limit,
                only,
                authoring_only,
            } = *args;
            let cfg = match read_config(&config) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let baseline = match baseline_config.as_deref().map(read_config).transpose() {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let (baseline, repology_baseline) = if full_reconciliation {
                (None, baseline)
            } else {
                (baseline, None)
            };
            let opts = RunOptions {
                verify_archives: !offline,
                jobs,
                limit_packages: limit,
                only_packages: only.into_iter().collect::<BTreeSet<_>>(),
                cache_path: cache,
                repology: repology_cache.map(|cache_dir| repology::Options {
                    cache_dir,
                    budget: repology_budget,
                    offline: offline || repology_offline,
                }),
                github_license: github_license_cache.map(|cache_path| github_license::Options {
                    cache_path,
                    budget: github_license_budget,
                    offline,
                }),
                baseline,
                repology_baseline,
                authoring_only,
            };
            match run_import(&cfg, &output, &opts) {
                Ok(stats) => {
                    println!(
                        "Imported {} packages ({} releases, {} deduplicated overlaps, {} archive failures)",
                        stats.published_packages,
                        stats.published_releases,
                        stats.deduplicated_overlaps,
                        stats.archive_failures,
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Validate { registry } => match validate_registry_dir(&registry) {
            Ok((pkgs, rels)) => {
                println!(
                    "Validated {pkgs} packages ({rels} releases) in {}",
                    registry.display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("validation failed: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

fn read_config(path: &std::path::Path) -> Result<ImportConfig, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("read config {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("parse config {}: {e}", path.display()))
}
