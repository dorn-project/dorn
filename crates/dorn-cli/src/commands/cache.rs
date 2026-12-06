use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use dorn_cache::{BuildKey, LocalBinaryCache, RemoteBinaryCache};
use dorn_cas::LocalCas;
use dorn_core::Digest;
use dorn_lockfile::Lockfile;
use serde::{Deserialize, Serialize};

use crate::{Error, paths::CachePaths};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Count unique local CAS objects and their total bytes.
    Stats,
    /// Remove unreferenced CAS objects and cached foreign archives at least one hour old.
    Gc {
        /// Report what would be removed without deleting it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Rehash CAS objects and report corruption.
    Verify,
    /// Publish an exact local build key to the configured remote.
    Push {
        /// Exact local build key (64 hexadecimal characters).
        key: BuildKey,
        /// Explicitly authorize writing to the remote.
        #[arg(long, required = true)]
        allow_write: bool,
        /// File containing the 32-byte Ed25519 seed for a configured pin.
        #[arg(long)]
        signing_key: PathBuf,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Roots {
    digests: BTreeSet<Digest>,
}

pub(super) fn register(paths: &CachePaths, manifest: &Path, lock: &Lockfile) -> Result<(), Error> {
    use std::io::Write;

    let dir = paths.root.join("roots");
    let io_error = |source| Error::Io {
        action: "write cache roots under",
        path: dir.clone(),
        source,
    };
    let key = Digest::of(
        manifest
            .canonicalize()
            .map_err(io_error)?
            .as_os_str()
            .as_encoded_bytes(),
    );
    let roots = Roots {
        digests: lock
            .packages
            .iter()
            .filter_map(|package| package.checksum)
            .collect(),
    };
    fs::create_dir_all(&dir).map_err(io_error)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
    let text = toml::to_string(&roots)
        .map_err(io::Error::other)
        .map_err(io_error)?;
    temp.write_all(text.as_bytes()).map_err(io_error)?;
    let name = if cfg!(windows) {
        key.hex()
    } else {
        key.to_string()
    };
    temp.persist(dir.join(format!("{name}.toml")))
        .map_err(|e| io_error(e.error))?;
    Ok(())
}

fn source_roots(dir: &Path) -> Result<BTreeSet<Digest>, Error> {
    let io_error = |source| Error::Io {
        action: "read cache roots under",
        path: dir.into(),
        source,
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(io_error(error)),
    };
    let mut marked = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if entry.path().extension().is_some_and(|ext| ext == "toml") {
            let text = fs::read_to_string(entry.path()).map_err(io_error)?;
            let roots: Roots = toml::from_str(&text)
                .map_err(io::Error::other)
                .map_err(io_error)?;
            marked.extend(roots.digests);
        }
    }
    Ok(marked)
}

pub(crate) fn run(
    action: Action,
    paths: Option<CachePaths>,
    manifest: impl FnOnce() -> PathBuf,
    offline: bool,
) -> Result<(), Error> {
    match action {
        Action::Stats => {
            let paths = paths.ok_or(Error::MissingCache)?;
            let cas = LocalCas::open(&paths.cas)?;
            let _lock = cas.lock(false)?;
            let (objects, bytes) = cas.stats()?;
            println!("{objects} CAS objects ({bytes} bytes)");
        }
        Action::Push {
            key,
            allow_write,
            signing_key,
        } => {
            if !allow_write || offline {
                return Err(Error::RegistryConfig(
                    "cache push requires --allow-write and cannot run offline".into(),
                ));
            }
            let path = manifest();
            let text = fs::read_to_string(&path).map_err(|source| Error::Io {
                action: "read",
                path,
                source,
            })?;
            let doc = toml::from_str(&text).map_err(dorn_manifest::Error::from)?;
            let config = super::lock::cache_config(&doc)?
                .ok_or_else(|| Error::RegistryConfig("no [cache] remote configured".into()))?;
            let paths = paths.ok_or(Error::MissingCache)?;
            let cas = LocalCas::open(&paths.cas)?;
            let _lock = cas.lock(false)?;
            let local = LocalBinaryCache {
                root: paths.binary_cache,
                cas: &cas,
            };
            RemoteBinaryCache::open(&local, &config.remote, &config.trusted_keys)
                .and_then(|remote| remote.push(&key, &signing_key))
                .map_err(dorn_build::Error::from)
                .map_err(Box::new)?;
            println!("pushed {}", key.hex());
        }
        Action::Verify => {
            let paths = paths.ok_or(Error::MissingCache)?;
            let cas = LocalCas::open(&paths.cas)?;
            let _lock = cas.lock(false)?;
            println!("verified {} CAS objects", cas.verify_all()?);
        }
        Action::Gc { dry_run } => {
            let paths = paths.ok_or(Error::MissingCache)?;
            let cas = LocalCas::open(&paths.cas)?;
            let _lock = cas.lock(true)?;
            let mut marked = source_roots(&paths.root.join("roots"))?;
            let cache = LocalBinaryCache {
                root: paths.binary_cache,
                cas: &cas,
            };
            cache
                .mark(&mut marked)
                .map_err(dorn_build::Error::from)
                .map_err(Box::new)?;
            let (objects, bytes) = cas.sweep(&marked, dry_run)?;
            let action = if dry_run { "would free" } else { "freed" };
            println!("{action} {bytes} bytes ({objects} CAS objects)");
            let (archives, bytes) = dorn_registry::ForeignRegistry::sweep_archives(
                &paths.root.join("registry"),
                &marked,
                dry_run,
            )?;
            if archives > 0 {
                println!("{action} {bytes} bytes ({archives} foreign archives)");
            }
        }
    }
    Ok(())
}
