use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use dorn_core::PackageName;

use crate::Error;

pub(crate) fn run(path: &Path) -> Result<(), Error> {
    let io_error = |action, file: &Path, source| Error::Io {
        action,
        path: file.to_owned(),
        source,
    };
    fs::create_dir_all(path).map_err(|err| io_error("create directory", path, err))?;
    let directory =
        fs::canonicalize(path).map_err(|err| io_error("resolve directory", path, err))?;
    let name = directory.file_name().unwrap_or_default().to_string_lossy();
    let name: PackageName = sanitize(&name).try_into()?;
    let manifest = path.join("dorn.toml");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&manifest)
        .map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                Error::ManifestExists(manifest.clone())
            } else {
                io_error("create manifest", &manifest, err)
            }
        })?;
    write!(
        file,
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[registries.default]\nprotocol = \"git\"\n"
    )
    .map_err(|err| io_error("write manifest", &manifest, err))
}

fn sanitize(name: &str) -> String {
    let mut name: String = name
        .chars()
        .map(|ch| match ch {
            'A'..='Z' => ch.to_ascii_lowercase(),
            'a'..='z' | '0'..='9' | '-' | '_' => ch,
            _ => '-',
        })
        .collect();
    let start = name.trim_start_matches(['-', '_']).len();
    name.drain(..name.len() - start);
    if name.is_empty() {
        return "package".into();
    }
    if !name.as_bytes()[0].is_ascii_lowercase() {
        name.insert_str(0, "pkg-");
    }
    name.truncate(64);
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_valid_package_names() {
        assert_eq!(sanitize("Example Project"), "example-project");
        assert_eq!(sanitize("__17bits"), "pkg-17bits");
        assert_eq!(sanitize(""), "package");
        assert_eq!(sanitize("東京"), "package");
        assert_eq!(sanitize(&"A".repeat(80)), "a".repeat(64));
    }
}
