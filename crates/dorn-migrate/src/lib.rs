//! Static migration of foreign metadata; never executes foreign recipes.

mod conan;
mod port;
mod project;
mod registry;
mod vcpkg;

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Seek, Write},
    path::Path,
};

use dorn_core::PackageName;
use toml::{Table, Value};

pub use registry::{ConanCenter, VcpkgFilesystem};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Yaml(#[from] serde_yaml_ng::Error),
    #[error(transparent)]
    Toml(#[from] toml::de::Error),
    #[error(transparent)]
    Name(#[from] dorn_core::Error),
    #[error(transparent)]
    Version(#[from] semver::Error),
    #[error("{0}")]
    UnsupportedRecipe(String),
    #[error("{0}")]
    Invalid(String),
}

#[derive(Clone, Copy)]
pub enum Ecosystem {
    Conan,
    Vcpkg,
}

impl Ecosystem {
    fn name(self) -> &'static str {
        match self {
            Self::Conan => "conan",
            Self::Vcpkg => "vcpkg",
        }
    }
}

struct Import {
    ecosystem: Ecosystem,
    registry: String,
    mappings: BTreeMap<String, PackageName>,
    /// Keep `<ecosystem>/<name>` names for foreign registry adapters.
    upstream: bool,
    warnings: Vec<String>,
}

impl Import {
    fn mapped(&self, name: &str) -> Result<PackageName, Error> {
        if self.upstream {
            return Ok(format!("{}/{name}", self.ecosystem.name()).parse()?);
        }
        let key = format!("{}:{name}", self.ecosystem.name());
        if let Some(mapped) = self.mappings.get(&key) {
            return Ok(mapped.clone());
        }
        match key.as_str() {
            "conan:zlib" | "vcpkg:zlib" => Ok("madler/zlib".parse()?),
            "conan:fmt" | "vcpkg:fmt" => Ok("fmtlib/fmt".parse()?),
            "conan:spdlog" | "vcpkg:spdlog" => Ok("gabime/spdlog".parse()?),
            _ => Ok(format!("{}/{name}", self.ecosystem.name()).parse()?),
        }
    }

    fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }
}

pub fn run(
    ecosystem: Ecosystem,
    input: &Path,
    out: &Path,
    registry: Option<&str>,
    map: Option<&Path>,
    fetch: bool,
) -> Result<(), Error> {
    let registry = registry.unwrap_or(ecosystem.name());
    if registry == "default"
        || !registry
            .parse::<PackageName>()
            .is_ok_and(|name| name.namespace().is_none())
    {
        return Err(Error::Invalid(format!(
            "invalid registry alias: {registry}"
        )));
    }
    let mut import = Import {
        ecosystem,
        registry: registry.into(),
        mappings: map
            .map(fs::read_to_string)
            .transpose()?
            .map(|text| toml::from_str(&text))
            .transpose()?
            .unwrap_or_default(),
        upstream: false,
        warnings: Vec::new(),
    };
    let locate = match ecosystem {
        Ecosystem::Conan => conan::locate,
        Ecosystem::Vcpkg => vcpkg::locate,
    };
    let (path, recipe) = locate(input)?;
    let batch = input.is_dir() && !path.is_file();
    let mut files = if batch || recipe {
        let paths = if batch {
            let mut paths = Vec::new();
            for entry in fs::read_dir(input)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    let (path, recipe) = locate(&entry.path())?;
                    if recipe && path.is_file() {
                        paths.push(path);
                    }
                }
            }
            if paths.is_empty() {
                return Err(Error::Invalid("no package recipes found".into()));
            }
            paths.sort();
            paths
        } else {
            vec![path]
        };
        let mut files = Vec::new();
        for path in paths {
            match port::convert(&mut import, &path, fetch, batch) {
                Ok(converted) => files.extend(converted),
                Err(reason) if batch => {
                    let relative = path
                        .parent()
                        .and_then(|p| p.strip_prefix(input).ok())
                        .unwrap_or(&path);
                    import.warn(format!(
                        "unconverted recipe {}: {reason}",
                        relative.display()
                    ));
                }
                Err(error) => return Err(error),
            }
        }
        if files
            .iter()
            .any(|(path, _)| path.starts_with("registry/index/"))
        {
            let config = registry_config(ecosystem, &import.registry, out)?;
            files.push((
                "registry/config.toml".into(),
                Output::Text(config.to_string()),
            ));
        }
        files
    } else {
        if fetch {
            return Err(Error::Invalid("--fetch requires a package recipe".into()));
        }
        let project = match ecosystem {
            Ecosystem::Conan => conan::project(&mut import, &path)?,
            Ecosystem::Vcpkg => vcpkg::project(&mut import, &path)?,
        };
        vec![(
            "dorn.toml".into(),
            Output::Text(project.manifest(&import).to_string()),
        )]
    };
    let mut report = format!(
        "# Migration report\n\nStatus: **{}**\n",
        if import.warnings.is_empty() {
            "converted"
        } else {
            "partial"
        }
    );
    for warning in import.warnings {
        report.push_str(&format!("\n- {}\n", warning.replace(['\r', '\n'], " ")));
    }
    files.push(("MIGRATION.md".into(), Output::Text(report)));
    let mut paths = std::collections::BTreeSet::new();
    for (relative, _) in &files {
        if !paths.insert(relative) {
            return Err(Error::Invalid(format!(
                "duplicate migration output: {relative}"
            )));
        }
        if out.join(relative).symlink_metadata().is_ok() {
            return Err(Error::Invalid(format!(
                "refusing to overwrite {}",
                out.join(relative).display()
            )));
        }
    }
    for (relative, contents) in files {
        let path = out.join(relative);
        let parent = path.parent().unwrap_or(out);
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        match contents {
            Output::Text(text) => tmp.write_all(text.as_bytes())?,
            Output::Archive(mut archive) => {
                archive.rewind()?;
                io::copy(&mut archive, &mut tmp)?;
            }
        }
        tmp.persist_noclobber(path).map_err(|err| err.error)?;
    }
    Ok(())
}

enum Output {
    Text(String),
    Archive(fs::File),
}

fn registry_config(ecosystem: Ecosystem, alias: &str, out: &Path) -> Result<Table, Error> {
    let output = std::path::absolute(out)?;
    let id = dorn_core::Digest::of(output.as_os_str().as_encoded_bytes()).hex();
    Ok(table([
        ("index", Value::Integer(1)),
        ("protocol", string("dorn")),
        (
            "url",
            string(format!(
                "https://migration.invalid/{}/{alias}/{id}/",
                ecosystem.name()
            )),
        ),
    ]))
}

fn string(value: impl ToString) -> Value {
    Value::String(value.to_string())
}

fn numeric_semver(value: &str) -> Option<semver::Version> {
    if let Ok(version) = value.parse() {
        return Some(version);
    }
    if !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let mut padded = value.to_owned();
    for _ in value.split('.').count()..3 {
        padded.push_str(".0");
    }
    padded.parse().ok()
}

fn table<const N: usize>(entries: [(&str, Value); N]) -> Table {
    entries
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_identity_distinguishes_separate_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("first"), dir.path().join("second")];
        let names = paths.each_ref().map(|out| {
            registry_config(Ecosystem::Vcpkg, "vcpkg", out).unwrap()["url"]
                .as_str()
                .unwrap()
                .to_owned()
        });
        assert_ne!(names[0], names[1]);
    }

    #[test]
    fn migrates_sibling_ports_in_one_run() {
        let root = tempfile::tempdir().unwrap();
        let ports = root.path().join("ports");
        let out = root.path().join("out");
        for (name, deps) in [("base", ""), ("top", "\"base\"")] {
            let path = ports.join(name);
            fs::create_dir_all(&path).unwrap();
            fs::write(
                path.join("vcpkg.json"),
                format!(r#"{{"name":"{name}","version":"1.0.0","dependencies":[{deps}]}}"#),
            )
            .unwrap();
            fs::write(
                path.join("portfile.cmake"),
                format!("vcpkg_from_github(REPO test/{name} REF v1 SHA512 {})\nvcpkg_cmake_configure(SOURCE_PATH source)", "0".repeat(128)),
            )
            .unwrap();
        }
        let unsupported = ports.join("unsupported");
        fs::create_dir(&unsupported).unwrap();
        fs::write(
            unsupported.join("vcpkg.json"),
            r#"{"name":"unsupported","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            unsupported.join("portfile.cmake"),
            "message(FATAL_ERROR unsupported)",
        )
        .unwrap();
        let dated = ports.join("dated");
        fs::create_dir(&dated).unwrap();
        fs::write(
            dated.join("vcpkg.json"),
            r#"{"name":"dated","version-date":"2026-01-01"}"#,
        )
        .unwrap();
        fs::copy(
            ports.join("base/portfile.cmake"),
            dated.join("portfile.cmake"),
        )
        .unwrap();
        run(Ecosystem::Vcpkg, &ports, &out, None, None, false).unwrap();
        assert!(
            fs::read_to_string(out.join("MIGRATION.md"))
                .unwrap()
                .contains("unconverted recipe dated")
        );
        assert!(!out.join("drafts/vcpkg/dated").exists());
        assert!(
            fs::read_to_string(out.join("MIGRATION.md"))
                .unwrap()
                .contains("unconverted recipe unsupported")
        );
        assert!(!out.join("drafts/vcpkg/unsupported").exists());
        let drafts = out.join("drafts/vcpkg");
        assert!(drafts.join("base/index-draft.toml").is_file());
        assert!(
            fs::read_to_string(drafts.join("top/index-draft.toml"))
                .unwrap()
                .contains("vcpkg/base")
        );
        let empty = root.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let error = run(Ecosystem::Vcpkg, &empty, &out, None, None, false).unwrap_err();
        assert!(error.to_string().contains("no package recipes found"));
    }
}
