//! Parses CLI arguments and dispatches commands. Does not implement subsystem policy.

mod commands;
pub mod paths;

use std::{path::PathBuf, process::ExitCode};

use boba_core::Target;
use clap::{ArgAction, Parser, Subcommand};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not implemented yet")]
    Unimplemented(&'static str),
    #[error("could not {action} {path:?}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("manifest already exists at {0:?}")]
    ManifestExists(PathBuf),
    #[error(transparent)]
    PackageName(#[from] boba_core::Error),
    #[error(transparent)]
    Manifest(#[from] boba_manifest::Error),
    #[error(transparent)]
    Registry(#[from] boba_registry::Error),
    #[error(transparent)]
    Resolver(#[from] boba_resolver::Error),
    #[error(transparent)]
    Lock(#[from] boba_lockfile::Error),
    #[error("{0}")]
    RegistryConfig(String),
    #[error("lockfile {0:?} would change; run boba lock without --locked")]
    LockWouldChange(PathBuf),
}

#[derive(Parser)]
#[command(name = "boba", version, about = "A C and C++ package manager")]
struct Cli {
    /// Project manifest path for commands that read a manifest.
    #[arg(long, global = true, value_name = "PATH", default_value = "boba.toml")]
    manifest_path: PathBuf,
    /// Override the per-user cache root.
    #[arg(long, global = true, value_name = "PATH")]
    cache_dir: Option<PathBuf>,
    /// Increase logging verbosity.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Compilation target as a Boba triple.
    #[arg(long, global = true, value_name = "TRIPLE")]
    target: Option<Target>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a project manifest.
    Init {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Resolve and lock dependencies.
    Lock {
        /// Fail if the lockfile is missing or would need to change.
        #[arg(long)]
        locked: bool,
    },
    /// Fetch locked package sources.
    Fetch,
    /// Build the project and its dependencies.
    Build,
    /// Materialize package artifacts.
    Install,
    /// Inspect available toolchains.
    Toolchain {
        #[command(subcommand)]
        action: commands::toolchain::Action,
    },
    /// Inspect the binary cache.
    Cache {
        #[command(subcommand)]
        action: commands::cache::Action,
    },
    /// Inspect ABI settings.
    Abi {
        #[command(subcommand)]
        action: commands::abi::Action,
    },
}

pub fn run() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return if error.use_stderr() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    let result = match cli.command {
        Command::Init { path } => commands::init::run(&path),
        Command::Lock { locked } => commands::lock::run(&cli.manifest_path, locked),
        Command::Fetch => commands::fetch::run(),
        Command::Build => commands::build::run(),
        Command::Install => commands::install::run(),
        Command::Toolchain { action } => commands::toolchain::run(action, cli.verbose),
        Command::Cache { action } => commands::cache::run(
            action,
            paths::CachePaths::resolve(cli.cache_dir.as_deref(), &Target::host().os, |key| {
                std::env::var_os(key)
            }),
        ),
        Command::Abi { action } => commands::abi::run(action),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            if matches!(error, Error::Unimplemented(_)) {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
