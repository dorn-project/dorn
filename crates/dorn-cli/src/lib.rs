//! Parses CLI arguments and dispatches commands. Does not implement subsystem policy.

mod commands;
pub mod config;
pub mod diagnostics;
#[doc(hidden)]
pub mod joint_search;
pub mod paths;

use std::{
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

use clap::{ArgAction, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use config::ColorChoice;
use dorn_core::{PackageId, Target};

#[cfg(test)]
mod reference;

#[derive(Debug, thiserror::Error)]
pub enum Error {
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
    #[error("invalid configuration in {path:?}: {message}")]
    Config { path: PathBuf, message: String },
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

const AFTER_HELP: &str = "\
Examples:
  dorn init                         Create a new dorn.toml manifest
  dorn lock --locked                Verify dorn.lock matches dorn.toml
  dorn install                      Resolve, build or reuse cache, and install
  dorn config --json                Show effective configuration as JSON
  dorn completions bash             Generate shell completions for Bash

Exit codes:
  0  Success
  1  Error (invalid arguments, I/O, resolution, build, or verification failure)";

#[derive(Parser)]
#[command(
    name = "dorn",
    version,
    about = "A deterministic, target-aware C and C++ package manager",
    after_help = AFTER_HELP
)]
struct Cli {
    /// Project manifest path for commands that read a manifest.
    #[arg(long, global = true, value_name = "PATH", default_value = "dorn.toml")]
    manifest_path: PathBuf,
    /// Override the per-user cache root (overrides DORN_HOME and config.toml).
    #[arg(long, global = true, value_name = "PATH")]
    cache_dir: Option<PathBuf>,
    /// Use cached registry metadata and fetched sources; do not request HTTP resources.
    #[arg(long, global = true)]
    offline: bool,
    /// Allow recipe steps without a sandbox when no sandbox is available.
    #[arg(long, global = true)]
    allow_unsandboxed: bool,
    /// Increase logging verbosity (repeat for more detail).
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Compilation target as a Dorn triple (defaults to the host triple).
    #[arg(long, global = true, value_name = "TRIPLE")]
    target: Option<Target>,
    /// Control colored diagnostic output (honors NO_COLOR and CLICOLOR_FORCE).
    #[arg(long, global = true, value_enum, value_name = "WHEN")]
    color: Option<ColorChoice>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a project manifest.
    Init {
        /// Directory in which to create dorn.toml.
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
        /// SBOM output format.
        #[arg(long, value_enum, default_value_t = SbomFormat::CyclonedxJson)]
        format: SbomFormat,
        /// Include a timestamp in the output.
        #[arg(long)]
        timestamp: bool,
    },
    /// Pack and publish the project to a local registry.
    Publish {
        /// Path to an initialized local registry.
        #[arg(long)]
        registry: PathBuf,
    },
    /// Import a Conan or vcpkg project, recipe, or directory of recipes without executing them.
    Migrate {
        /// Source ecosystem.
        #[arg(value_enum)]
        ecosystem: MigrationEcosystem,
        /// Path to a project manifest, recipe, or directory of recipes.
        path: PathBuf,
        /// Output directory.
        #[arg(long, default_value = ".")]
        out: PathBuf,
        /// Registry alias for imported dependencies (defaults to the ecosystem name).
        #[arg(long)]
        registry: Option<String>,
        /// TOML file with custom package name mappings.
        #[arg(long)]
        map: Option<PathBuf>,
        /// Download recipe sources and verify their pinned checksums.
        #[arg(long)]
        fetch: bool,
    },
    /// Build the project's locked dependencies.
    Build {
        /// Build profile.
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
        /// Build profile.
        #[arg(long, value_enum, default_value_t = Profile::Release)]
        profile: Profile,
        /// Verify installed files against their receipts without building.
        #[arg(long)]
        verify: bool,
    },
    /// Remove unmodified files owned by a package's receipts.
    Uninstall {
        /// Name of the installed package.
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
    /// Inspect and maintain local caches, or publish an entry to a remote binary cache.
    Cache {
        #[command(subcommand)]
        action: commands::cache::Action,
    },
    /// Inspect ABI settings.
    Abi {
        #[command(subcommand)]
        action: commands::abi::Action,
    },
    /// Show effective user configuration and resolved cache paths.
    Config {
        /// Output configuration as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Generate shell completion scripts for bash, zsh, fish, powershell, or elvish.
    Completions {
        /// Target shell.
        #[arg(value_enum)]
        shell: Shell,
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

fn write_stdout(write: impl FnOnce(&mut dyn io::Write) -> io::Result<()>) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    write(&mut out)
        .and_then(|()| io::Write::flush(&mut out))
        .map_err(|source| Error::Io {
            action: "write",
            path: PathBuf::from("<stdout>"),
            source,
        })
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
    if let Command::Completions { shell } = cli.command {
        let result = write_stdout(|out| {
            use clap_complete::Generator;
            let mut cmd = Cli::command();
            cmd.set_bin_name("dorn");
            cmd.build();
            shell.try_generate(&cmd, out)
        });
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprint!("{}", diagnostics::render_error(&error, false));
                ExitCode::FAILURE
            }
        };
    }
    let host = Target::host();
    let env = |key: &str| std::env::var_os(key);
    let fallback_color = diagnostics::should_use_color(
        config::resolve_color(cli.color, &config::UserConfig::default(), env).0,
        io::stderr().is_terminal(),
    );
    let loaded_config = match config::load(&host.os, env) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprint!("{}", diagnostics::render_error(&error, fallback_color));
            return ExitCode::FAILURE;
        }
    };
    let color_resolved = config::resolve_color(cli.color, &loaded_config.values, env);
    let use_color = diagnostics::should_use_color(color_resolved.0, io::stderr().is_terminal());
    let offline_resolved = match config::resolve_offline(cli.offline, &loaded_config.values, env) {
        Ok(resolved) => resolved,
        Err(error) => {
            eprint!("{}", diagnostics::render_error(&error, use_color));
            return ExitCode::FAILURE;
        }
    };
    let offline = offline_resolved.0;
    let cache_resolved = config::resolve_cache_paths(
        cli.cache_dir.as_deref(),
        &loaded_config.values,
        &host.os,
        env,
    );
    let cache_paths = || cache_resolved.0.clone();
    let manifest_path = || commands::lock::workspace_manifest(&cli.manifest_path);
    let build_policy = commands::build::BuildPolicy {
        offline,
        allow_unsandboxed: cli.allow_unsandboxed,
    };
    let result = match cli.command {
        Command::Init { path } => commands::init::run(&path),
        Command::Publish { registry } => commands::publish::run(&cli.manifest_path, &registry),
        Command::Migrate {
            ecosystem,
            path,
            out,
            registry,
            map,
            fetch,
        } => {
            if offline && fetch {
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
            offline,
            cli.target.as_ref().unwrap_or(&host),
            cli.verbose > 0,
        ),
        Command::Fetch => cache_paths().ok_or(Error::MissingCache).and_then(|paths| {
            commands::fetch::run(
                &manifest_path(),
                cli.target.as_ref().unwrap_or(&host),
                &paths,
                offline,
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
                        offline,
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
            commands::cache::run(action, cache_paths(), manifest_path, offline)
        }
        Command::Abi { action } => commands::abi::run(action),
        Command::Config { json } => {
            let effective = config::EffectiveConfig::build(
                &host,
                &loaded_config,
                cache_resolved,
                offline_resolved,
                color_resolved,
            );
            let text = if json {
                serde_json::to_string_pretty(&effective).map(|text| text + "\n")
            } else {
                Ok(effective.format_text())
            };
            text.map_err(Error::from)
                .and_then(|text| write_stdout(|out| out.write_all(text.as_bytes())))
        }
        Command::Completions { .. } => unreachable!("handled before configuration loading"),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprint!("{}", diagnostics::render_error(&error, use_color));
            ExitCode::FAILURE
        }
    }
}
