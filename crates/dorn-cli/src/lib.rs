//! Parses CLI arguments and dispatches commands. Does not implement subsystem policy.

mod commands;
#[doc(hidden)]
pub mod joint_search;
pub mod paths;

use std::{path::PathBuf, process::ExitCode};

use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use dorn_core::{PackageId, Target};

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
    PackageName(#[from] dorn_core::Error),
    #[error(transparent)]
    Manifest(#[from] dorn_manifest::Error),
    #[error(transparent)]
    Registry(#[from] dorn_registry::Error),
    #[error(transparent)]
    Resolver(#[from] dorn_resolver::Error),
    #[error(transparent)]
    Lock(#[from] dorn_lockfile::Error),
    #[error("{0}")]
    RegistryConfig(String),
    #[error("lockfile {0:?} would change; run dorn lock without --locked")]
    LockWouldChange(PathBuf),
    #[error("lockfile {0:?} is missing; run dorn lock")]
    MissingLock(PathBuf),
    #[error("could not resolve a cache root; set --cache-dir or DORN_HOME")]
    MissingCache,
    #[error("package has no locked source checksum: {0:?}")]
    MissingSourceChecksum(PackageId),
    #[error("no toolchain found for {target}{details}")]
    NoToolchain { target: Target, details: String },
    #[error("unsupported build backend {backend} for {package:?}")]
    UnsupportedBackend {
        package: Box<PackageId>,
        backend: String,
    },
    #[error(transparent)]
    Cas(#[from] dorn_cas::Error),
    #[error(transparent)]
    Toolchain(#[from] dorn_toolchain::Error),
    #[error(transparent)]
    Planner(#[from] Box<dorn_planner::Error>),
    #[error(transparent)]
    Build(#[from] Box<dorn_build::Error>),
    #[error(transparent)]
    Install(#[from] Box<dorn_install::Error>),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Migration(#[from] dorn_migrate::Error),
}

#[derive(Parser)]
#[command(name = "dorn", version, about = "A C and C++ package manager")]
struct Cli {
    /// Project manifest path for commands that read a manifest.
    #[arg(long, global = true, value_name = "PATH", default_value = "dorn.toml")]
    manifest_path: PathBuf,
    /// Override the per-user cache root.
    #[arg(long, global = true, value_name = "PATH")]
    cache_dir: Option<PathBuf>,
    /// Use cached registry metadata and fetched sources; do not request HTTP resources.
    #[arg(long, global = true)]
    offline: bool,
    /// Allow recipe steps without a sandbox when bubblewrap is unavailable.
    #[arg(long, global = true)]
    allow_unsandboxed: bool,
    /// Increase logging verbosity.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Compilation target as a Dorn triple.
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
    /// Export the selected locked dependency graph.
    Sbom {
        #[arg(long, value_enum, default_value_t = SbomFormat::CyclonedxJson)]
        format: SbomFormat,
        #[arg(long)]
        timestamp: bool,
    },
    /// Pack and publish the project to a local registry.
    Publish {
        #[arg(long)]
        registry: PathBuf,
        #[arg(long)]
        signing_key: Option<PathBuf>,
    },
    /// Import a Conan or vcpkg project, recipe, or directory of recipes without executing them.
    Migrate {
        #[arg(value_enum)]
        ecosystem: MigrationEcosystem,
        path: PathBuf,
        #[arg(long, default_value = ".")]
        out: PathBuf,
        #[arg(long)]
        registry: Option<String>,
        #[arg(long)]
        map: Option<PathBuf>,
        /// Download recipe sources and verify their pinned checksums.
        #[arg(long)]
        fetch: bool,
    },
    /// Build the project's locked dependencies.
    Build {
        #[arg(long, value_enum, default_value_t = Profile::Release)]
        profile: Profile,
        /// Export compiler commands, consumer flags and CMake presets under .dorn/targets/<target>.
        #[arg(long)]
        compile_commands: bool,
    },
    /// Resolve dependencies if needed and materialize package artifacts.
    Install {
        /// Absolute destination (default: .dorn/prefix for host, .dorn/targets/<target>/prefix otherwise).
        #[arg(long)]
        prefix: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Profile::Release)]
        profile: Profile,
        /// Verify installed files against their receipts without building.
        #[arg(long)]
        verify: bool,
    },
    /// Remove unmodified files owned by a package's receipts.
    Uninstall {
        package: dorn_core::PackageName,
        /// Absolute destination (default: .dorn/prefix for host, .dorn/targets/<target>/prefix otherwise).
        #[arg(long)]
        prefix: Option<PathBuf>,
    },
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

#[derive(Clone, Copy, ValueEnum)]
enum SbomFormat {
    CyclonedxJson,
}

#[derive(Clone, Copy, ValueEnum)]
enum MigrationEcosystem {
    Conan,
    Vcpkg,
}

#[derive(Clone, Copy, ValueEnum)]
enum Profile {
    Release,
    Debug,
}

impl Profile {
    fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Debug => "debug",
        }
    }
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
    let host = Target::host();
    let cache_paths = || {
        paths::CachePaths::resolve(cli.cache_dir.as_deref(), &host.os, |key| {
            std::env::var_os(key)
        })
    };
    let manifest_path = || commands::lock::workspace_manifest(&cli.manifest_path);
    let build_policy = commands::build::BuildPolicy {
        offline: cli.offline,
        allow_unsandboxed: cli.allow_unsandboxed,
    };
    let result = match cli.command {
        Command::Init { path } => commands::init::run(&path),
        Command::Publish {
            registry,
            signing_key,
        } => commands::publish::run(&cli.manifest_path, &registry, signing_key.as_deref()),
        Command::Migrate {
            ecosystem,
            path,
            out,
            registry,
            map,
            fetch,
        } => {
            if cli.offline && fetch {
                Err(
                    dorn_migrate::Error::Invalid("--fetch cannot be used with --offline".into())
                        .into(),
                )
            } else {
                dorn_migrate::run(
                    match ecosystem {
                        MigrationEcosystem::Conan => dorn_migrate::Ecosystem::Conan,
                        MigrationEcosystem::Vcpkg => dorn_migrate::Ecosystem::Vcpkg,
                    },
                    &path,
                    &out,
                    registry.as_deref(),
                    map.as_deref(),
                    fetch,
                )
                .map_err(Into::into)
            }
        }
        Command::Sbom {
            format: SbomFormat::CyclonedxJson,
            timestamp,
        } => commands::sbom::run(
            &manifest_path(),
            cli.target.as_ref().unwrap_or(&host),
            timestamp,
        ),
        Command::Lock { locked } => commands::lock::run(
            &manifest_path(),
            locked,
            cache_paths().as_ref(),
            cli.offline,
            cli.target.as_ref().unwrap_or(&host),
            cli.verbose > 0,
        ),
        Command::Fetch => cache_paths().ok_or(Error::MissingCache).and_then(|paths| {
            commands::fetch::run(
                &manifest_path(),
                cli.target.as_ref().unwrap_or(&host),
                &paths,
                cli.offline,
            )
        }),
        Command::Build {
            profile,
            compile_commands,
        } => cache_paths().ok_or(Error::MissingCache).and_then(|paths| {
            commands::build::run(
                &manifest_path(),
                cli.target.clone().unwrap_or_else(|| host.clone()),
                profile.as_str(),
                &paths,
                build_policy,
                compile_commands,
            )
        }),
        Command::Install {
            prefix,
            profile,
            verify,
        } => cache_paths().ok_or(Error::MissingCache).and_then(|paths| {
            let manifest = manifest_path();
            let target = cli.target.unwrap_or(host);
            let prefix = commands::install::prefix(&manifest, prefix, &paths, &target)?;
            if !verify {
                match commands::fetch::read_lock(&manifest) {
                    Err(Error::MissingLock(_)) => commands::lock::run(
                        &manifest,
                        false,
                        Some(&paths),
                        cli.offline,
                        &target,
                        cli.verbose > 0,
                    )?,
                    result => {
                        result?;
                    }
                }
            }
            commands::install::run(
                &manifest,
                prefix,
                &paths,
                target,
                profile.as_str(),
                verify,
                build_policy,
            )
        }),
        Command::Uninstall { package, prefix } => {
            cache_paths().ok_or(Error::MissingCache).and_then(|paths| {
                let target = cli.target.as_ref().unwrap_or(&host);
                let prefix = commands::install::prefix(&manifest_path(), prefix, &paths, target)?;
                commands::install::uninstall(&prefix, &paths, &package)
            })
        }
        Command::Toolchain { action } => commands::toolchain::run(action, cli.verbose),
        Command::Cache { action } => {
            commands::cache::run(action, cache_paths(), manifest_path, cli.offline)
        }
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
