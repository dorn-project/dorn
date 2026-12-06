use std::{collections::BTreeSet, fs, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use dorn_import::{ImportConfig, RunOptions, repology, run_import, validate_registry_dir};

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
    Run {
        /// Path to import TOML configuration file.
        #[arg(long)]
        config: PathBuf,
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
        /// Skip network archive and Repology fetching (only use pre-populated caches).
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
    },
    /// Validate every Git registry package shard and sidecar in a registry directory.
    Validate {
        /// Target Dorn Git registry directory.
        #[arg(long)]
        registry: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Run {
            config,
            output,
            cache,
            repology_cache,
            repology_budget,
            repology_offline,
            offline,
            jobs,
            limit,
            only,
            authoring_only,
        } => {
            let text = match fs::read_to_string(&config) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: read config {}: {e}", config.display());
                    return ExitCode::FAILURE;
                }
            };
            let cfg: ImportConfig = match toml::from_str(&text) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: parse config {}: {e}", config.display());
                    return ExitCode::FAILURE;
                }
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
