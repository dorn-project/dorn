//! Static migration of foreign metadata; never executes foreign recipes.

mod conan;
mod port;
mod project;
mod vcpkg;

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Seek, Write},
    path::Path,
};

use boba_core::PackageName;
use toml::{Table, Value};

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
    Name(#[from] boba_core::Error),
    #[error(transparent)]
    Version(#[from] semver::Error),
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
    warnings: Vec<String>,
}

impl Import {
    fn mapped(&self, name: &str) -> Result<PackageName, Error> {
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
        warnings: Vec::new(),
    };
    let (path, recipe) = match ecosystem {
        Ecosystem::Conan => conan::locate(input),
        Ecosystem::Vcpkg => vcpkg::locate(input),
    }?;
    let mut files = if recipe {
        port::convert(&mut import, &path, fetch)?
    } else {
        if fetch {
            return Err(Error::Invalid("--fetch requires a package recipe".into()));
        }
        let project = match ecosystem {
            Ecosystem::Conan => conan::project(&mut import, &path)?,
            Ecosystem::Vcpkg => vcpkg::project(&mut import, &path)?,
        };
        vec![(
            "boba.toml".into(),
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
    for (relative, _) in &files {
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
