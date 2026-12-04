use std::{
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};

use boba_core::SourceId;
use boba_manifest::{BuildBackend, Manifest};
use flate2::{Compression, GzBuilder};
use glob::{MatchOptions, Pattern};
use sha2::{Digest, Sha256};
use toml::{Table, Value};

use crate::Error;

pub(crate) fn run(manifest: &Path, registry_path: &Path, key: Option<&Path>) -> Result<(), Error> {
    let root = super::lock::project_dir(manifest);
    let registry = boba_registry::LocalRegistry::open(registry_path)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let root = root.canonicalize()?;
        if registry_path.canonicalize()?.starts_with(&root) {
            return Err("registry must be outside the project being published".into());
        }
        let key = key.map(Path::canonicalize).transpose()?;
        let manifest = Manifest::from_path(manifest)?;
        let package = &manifest.package;
        let compile = |patterns: &[String]| {
            patterns
                .iter()
                .map(|pattern| Pattern::new(pattern))
                .collect::<Result<Vec<_>, _>>()
        };
        let include = compile(&package.include)?;
        let exclude = compile(&package.exclude)?;
        let mut files = Vec::new();
        collect(&root, &root, &include, &exclude, &mut files)?;
        if files.is_empty() {
            return Err("package selection is empty".into());
        }
        files.sort_unstable();
        let mut archive = tempfile::tempfile()?;
        let gzip = GzBuilder::new()
            .mtime(0)
            .operating_system(255)
            .write(&mut archive, Compression::default());
        let mut tar = tar::Builder::new(gzip);
        for (path, name) in files {
            if key.as_ref().is_some_and(|key| key == &path) {
                return Err("signing key is selected for inclusion; exclude it or move it outside the project".into());
            }
            let file = File::open(&path)?;
            let meta = file.metadata()?;
            let mut header = tar::Header::new_gnu();
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let executable = false;
            header.set_mode(if executable { 0o755 } else { 0o644 });
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_size(meta.len());
            tar.append_data(&mut header, &name, file)?;
        }
        tar.into_inner()?.finish()?;
        archive.rewind()?;
        let mut sha256 = Sha256::new();
        let mut buf = [0; 8192];
        loop {
            let bytes = archive.read(&mut buf)?;
            if bytes == 0 {
                break;
            }
            sha256.update(&buf[..bytes]);
        }
        archive.rewind()?;
        let entry = entry(&manifest, format!("{:x}", sha256.finalize()))?;
        registry.publish(&package.name, entry, archive, key.as_deref())?;
        println!(
            "published {} {} to {}",
            package.name,
            package.version,
            registry_path.display()
        );
        Ok(())
    })();
    result.map_err(|error| Error::RegistryConfig(format!("publish: {error}")))
}

fn collect(
    root: &Path,
    dir: &Path,
    include: &[Pattern],
    exclude: &[Pattern],
    files: &mut Vec<(PathBuf, String)>,
) -> io::Result<()> {
    let options = MatchOptions {
        require_literal_separator: true,
        ..MatchOptions::new()
    };
    let matches = |patterns: &[Pattern], name: &str| {
        patterns
            .iter()
            .any(|pattern| pattern.matches_with(name, options))
    };
    for item in fs::read_dir(dir)? {
        let item = item?;
        if dir == root
            && [".git", ".boba", "target"]
                .iter()
                .any(|name| item.file_name() == *name)
        {
            continue;
        }
        let path = item.path();
        let name = path
            .strip_prefix(root)
            .expect("walk stays below root")
            .iter()
            .map(|part| {
                part.to_str()
                    .ok_or_else(|| io::Error::other("non-UTF-8 package path"))
            })
            .collect::<io::Result<Vec<_>>>()?
            .join("/");
        if matches(exclude, &name) {
            continue;
        }
        let kind = item.file_type()?;
        if kind.is_dir() {
            collect(root, &path, include, exclude, files)?;
        } else if include.is_empty() || matches(include, &name) {
            boba_cache::validate_path(&name).map_err(io::Error::other)?;
            if !kind.is_file() {
                return Err(io::Error::other(format!(
                    "cannot publish non-regular file {name:?}"
                )));
            }
            files.push((path, name));
        }
    }
    Ok(())
}

fn entry(manifest: &Manifest, sha256: String) -> Result<Table, Box<dyn std::error::Error>> {
    let mut entry = Table::new();
    entry.insert(
        "version".into(),
        Value::String(manifest.package.version.to_string()),
    );
    entry.insert("sha256".into(), Value::String(sha256));
    entry.insert("features".into(), Value::try_from(&manifest.features)?);
    if let Some(build) = &manifest.build {
        let backend = match build.backend {
            BuildBackend::Cmake => "cmake",
            BuildBackend::Meson => "meson",
            BuildBackend::Autotools => "autotools",
            BuildBackend::Recipe | BuildBackend::BobaNative => "recipe",
            BuildBackend::Msbuild => "msbuild",
        };
        entry.insert(
            "build".into(),
            Value::Table(Table::from_iter([
                ("backend".into(), Value::String(backend.into())),
                ("options".into(), Value::try_from(&build.options)?),
            ])),
        );
    }
    let dependencies = manifest
        .dependencies()
        .into_iter()
        .map(|dependency| {
            if matches!(dependency.source, SourceId::Path(_)) {
                return Err("path dependencies cannot be published".into());
            }
            let mut value = Table::from_iter([
                ("name".into(), Value::String(dependency.name.to_string())),
                (
                    "source".into(),
                    Value::String(dependency.source.to_string()),
                ),
                ("req".into(), Value::String(dependency.req.to_string())),
                ("features".into(), Value::try_from(&dependency.features)?),
                ("optional".into(), Value::Boolean(dependency.optional)),
                (
                    "default-features".into(),
                    Value::Boolean(dependency.default_features),
                ),
            ]);
            if let Some(cfg) = dependency.cfg {
                value.insert("cfg".into(), Value::String(cfg.to_string()));
            }
            Ok(Value::Table(value))
        })
        .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
    entry.insert("dependency".into(), Value::Array(dependencies));
    Ok(entry)
}
