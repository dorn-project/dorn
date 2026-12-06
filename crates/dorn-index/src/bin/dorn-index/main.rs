mod checkout;

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use dorn_index::{FORMAT_VERSION, Manifest};

use checkout::{Checkout, Result, at};

#[derive(Parser)]
#[command(about = "Build and verify a Dorn Git registry v1 checkout")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Regenerate the manifest and package shards from packages/**/index.json.
    Build {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        registry: String,
        /// Checkout containing the prior published snapshot.
        #[arg(long)]
        previous: Option<PathBuf>,
    },
    /// Verify generated files and recipe/patch digests.
    #[command(visible_alias = "validate")]
    Verify {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        registry: String,
        /// Checkout containing the prior published snapshot.
        #[arg(long)]
        previous: Option<PathBuf>,
    },
}

fn run(args: Args) -> Result<()> {
    match args.command {
        Command::Build {
            root,
            registry,
            previous,
        } => Checkout::load(&root)?.build(
            Manifest {
                schema: FORMAT_VERSION,
                registry,
                packages: Default::default(),
            },
            previous.as_deref(),
        ),
        Command::Verify {
            root,
            registry,
            previous,
        } => {
            let checkout = Checkout::load(&root)?;
            let manifest = checkout.check()?;
            if manifest.registry != registry {
                at(
                    &root.join(dorn_index::MANIFEST_PATH),
                    Err(dorn_index::Error::RegistryIdentity),
                )?;
            }
            if let Some(previous) = previous {
                checkout.check_previous(&previous, &manifest)?;
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("dorn-index: {err}");
            ExitCode::FAILURE
        }
    }
}
