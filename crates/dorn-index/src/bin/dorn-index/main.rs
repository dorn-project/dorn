mod checkout;

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::{Parser, Subcommand};
use dorn_index::{FORMAT_VERSION, Manifest, SIGNATURES_PATH, Signatures};
use ed25519_dalek::SigningKey;
use zeroize::Zeroizing;

use checkout::{Checkout, Result, at, write};

#[derive(Parser)]
#[command(about = "Build, sign and verify a Dorn Git registry v2 checkout")]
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
        #[arg(long)]
        sequence: u64,
        /// Issuance time as Unix UTC seconds.
        #[arg(long)]
        issued_at: u64,
        /// Expiration time as Unix UTC seconds.
        #[arg(long)]
        expires_at: u64,
        /// Checkout containing the prior published snapshot.
        #[arg(long)]
        previous: Option<PathBuf>,
    },
    /// Validate and sign the current manifest using raw 32-byte key files.
    Sign {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        /// Seed file (repeat to sign with multiple keys for rotation).
        #[arg(long, required = true)]
        key: Vec<PathBuf>,
    },
    /// Generate an Ed25519 seed and a public pin without overwriting existing files.
    Keygen {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        public_key: PathBuf,
    },
    /// Verify generated files, recipe/patch digests and signature against trusted pins.
    #[command(visible_alias = "validate")]
    Verify {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        registry: String,
        /// Out-of-band public pin file (repeat to trust multiple keys).
        #[arg(long, required = true)]
        trusted_key: Vec<PathBuf>,
        /// Unix UTC seconds for historical checks (defaults to the current time).
        #[arg(long)]
        now: Option<u64>,
        /// Checkout containing the prior published snapshot.
        #[arg(long)]
        previous: Option<PathBuf>,
    },
}

fn read_seed(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let mut seed = Zeroizing::new([0; 32]);
    let mut file = at(path, File::open(path))?;
    at(path, file.read_exact(&mut *seed))?;
    if at(path, file.read(&mut [0]))? != 0 {
        return Err(format!("{}: expected exactly 32 seed bytes", path.display()).into());
    }
    Ok(seed)
}

fn keygen(key: &Path, public_key: &Path) -> Result<()> {
    let mut seed = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *seed).map_err(|e| format!("could not generate Ed25519 seed: {e}"))?;
    let pin = format!(
        "ed25519:{}\n",
        STANDARD.encode(SigningKey::from_bytes(&seed).verifying_key().as_bytes())
    );
    let mut files = Vec::new();
    for (path, bytes) in [(key, seed.as_slice()), (public_key, pin.as_bytes())] {
        match fs::symlink_metadata(path) {
            Ok(_) => return Err(format!("{}: refusing to overwrite file", path.display()).into()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return at(path, Err(err)),
        }
        let mut file = at(
            path,
            tempfile::NamedTempFile::new_in(checkout::parent(path)),
        )?;
        at(path, file.write_all(bytes))?;
        files.push((path, file));
    }
    for (path, file) in files {
        at(path, file.persist_noclobber(path))?;
    }
    Ok(())
}

fn run(args: Args) -> Result<()> {
    match args.command {
        Command::Build {
            root,
            registry,
            sequence,
            issued_at,
            expires_at,
            previous,
        } => Checkout::load(&root)?.build(
            Manifest {
                schema: FORMAT_VERSION,
                registry,
                sequence,
                issued_at,
                expires_at,
                packages: Default::default(),
            },
            previous.as_deref(),
        ),
        Command::Sign { root, key } => {
            let checkout = Checkout::load(&root)?;
            let manifest = checkout.check()?;
            let mut seeds = Zeroizing::new(Vec::<[u8; 32]>::with_capacity(key.len()));
            for path in &key {
                seeds.push(*read_seed(path)?);
            }
            let bytes = Signatures::sign(&manifest, &seeds)?.canonical_bytes()?;
            write(&root.join(SIGNATURES_PATH), &bytes)
        }
        Command::Keygen { key, public_key } => {
            if checkout::parent(&key).canonicalize()?
                == checkout::parent(&public_key).canonicalize()?
                && key.file_name() == public_key.file_name()
            {
                return Err("seed and public pin need distinct paths".into());
            }
            keygen(&key, &public_key)
        }
        Command::Verify {
            root,
            registry,
            trusted_key,
            now,
            previous,
        } => {
            let checkout = Checkout::load(&root)?;
            let manifest = checkout.check()?;
            let path = root.join(SIGNATURES_PATH);
            let bytes = checkout::read(&path)?;
            let signatures = at(&path, Signatures::parse(&bytes))?;
            let pins = trusted_key
                .iter()
                .map(|pin| {
                    Ok(at(pin, fs::read_to_string(pin))?
                        .trim_end_matches(['\r', '\n'])
                        .to_owned())
                })
                .collect::<Result<Vec<_>>>()?;
            at(&path, signatures.verify(&manifest, &registry, &pins))?;
            let now = match now {
                Some(now) => now,
                None => SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            };
            if !(manifest.issued_at..manifest.expires_at).contains(&now) {
                return Err(format!(
                    "{}: manifest is not yet valid or has expired",
                    root.join(dorn_index::MANIFEST_PATH).display()
                )
                .into());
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
