use std::{
    fs,
    path::{Path, PathBuf},
};

use dorn_core::cfg::CfgExpr;
use serde::Deserialize;

use crate::{
    Error, Import,
    project::{Dependency, Project},
};

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Metadata {
    pub name: Option<String>,
    version: Option<String>,
    version_semver: Option<String>,
    version_string: Option<String>,
    version_date: Option<String>,
    #[serde(default)]
    pub port_version: u32,
    #[serde(default)]
    dependencies: Vec<Dep>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Dep {
    Name(String),
    Detailed(Detail),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Detail {
    name: String,
    #[serde(rename = "version>=")]
    version: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    default_features: Option<bool>,
    platform: Option<String>,
    #[serde(default)]
    host: bool,
}

pub(crate) fn locate(path: &Path) -> Result<(PathBuf, bool), Error> {
    let path = if path.is_dir() || path.file_name().is_some_and(|n| n == "portfile.cmake") {
        if path.is_dir() {
            path.join("vcpkg.json")
        } else {
            path.with_file_name("vcpkg.json")
        }
    } else {
        path.to_owned()
    };
    let recipe = path.with_file_name("portfile.cmake").is_file();
    Ok((path, recipe))
}

impl Metadata {
    pub fn read(path: &Path) -> Result<Self, Error> {
        Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
    }

    pub fn raw_version(&self) -> Option<&str> {
        self.version_semver
            .as_deref()
            .or(self.version.as_deref())
            .or(self.version_string.as_deref())
            .or(self.version_date.as_deref())
    }

    pub fn version(&self) -> Option<semver::Version> {
        if let Some(value) = &self.version {
            return crate::numeric_semver(value);
        }
        self.raw_version()?.parse().ok()
    }

    pub fn dependencies(self, import: &mut Import) -> Vec<Dependency> {
        for key in [
            "builtin-baseline",
            "overrides",
            "supports",
            "default-features",
            "features",
        ] {
            if self.extra.contains_key(key) {
                import.warn(format!("vcpkg {key} needs manual translation"));
            }
        }
        let mut deps = Vec::<Dependency>::new();
        for dep in self.dependencies {
            let dep = match dep {
                Dep::Name(name) => Detail {
                    name,
                    version: None,
                    features: vec![],
                    default_features: None,
                    platform: None,
                    host: false,
                },
                Dep::Detailed(detail) => detail,
            };
            if dep.host {
                import.warn(format!("skipped host dependency {}", dep.name));
                continue;
            }
            let parsed = (|| {
                let name = import.mapped(&dep.name).ok()?;
                let req = match dep.version {
                    Some(value) => {
                        let (version, port) = value.split_once('#').unwrap_or((&value, "0"));
                        if port != "0" {
                            return None;
                        }
                        let version = crate::numeric_semver(version)?;
                        format!(">={version}").parse().ok()?
                    }
                    None => semver::VersionReq::STAR,
                };
                let cfg = match dep.platform {
                    Some(value) => Some(platform(&value)?),
                    None => None,
                };
                let mut features = dep.features;
                // vcpkg spells "no default features" as the pseudo-feature `core`.
                let core = features.iter().any(|feature| feature == "core");
                features.retain(|feature| feature != "core");
                features.sort();
                features.dedup();
                Some(Dependency {
                    name,
                    req,
                    cfg,
                    features,
                    default_features: !core && dep.default_features.unwrap_or(true),
                })
            })();
            match parsed {
                Some(dep)
                    if !deps
                        .iter()
                        .any(|given| given.name == dep.name && given.cfg == dep.cfg) =>
                {
                    deps.push(dep)
                }
                _ => import.warn(format!(
                    "skipped unmappable or repeated dependency {}",
                    dep.name
                )),
            }
        }
        deps
    }
}

pub(crate) fn project(import: &mut Import, path: &Path) -> Result<Project, Error> {
    let meta = Metadata::read(path)?;
    let name = meta.name.as_deref().unwrap_or("migrated-project").parse()?;
    let version = meta.version().unwrap_or_else(|| {
        if let Some(raw) = meta.raw_version() {
            import.warn(format!(
                "non-SemVer version {raw:?}; supply a native version before use"
            ));
        }
        semver::Version::new(0, 0, 0)
    });
    Ok(Project {
        name,
        version,
        deps: meta.dependencies(import),
    })
}

fn platform(input: &str) -> Option<String> {
    fn eat(input: &mut &str, token: char) -> bool {
        *input = input.trim_start();
        if let Some(rest) = input.strip_prefix(token) {
            *input = rest;
            true
        } else {
            false
        }
    }
    fn atom(input: &mut &str, depth: u16) -> Option<String> {
        if depth > 64 {
            return None;
        }
        if eat(input, '!') {
            return Some(format!("not({})", atom(input, depth + 1)?));
        }
        if eat(input, '(') {
            let result = group(input, '|', depth + 1)?;
            return eat(input, ')').then_some(result);
        }
        let end = input
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(input.len());
        let (name, rest) = input.split_at(end);
        *input = rest;
        Some(match name {
            "windows" | "linux" => format!("target_os = {name:?}"),
            "osx" => r#"target_os = "macos""#.into(),
            "x64" => r#"target_arch = "x86_64""#.into(),
            "arm64" => r#"target_arch = "aarch64""#.into(),
            _ => return None,
        })
    }
    fn group(input: &mut &str, op: char, depth: u16) -> Option<String> {
        let mut parts = Vec::new();
        loop {
            parts.push(if op == '|' {
                group(input, '&', depth)?
            } else {
                atom(input, depth)?
            });
            if !eat(input, op) {
                break;
            }
        }
        if parts.len() == 1 {
            parts.pop()
        } else {
            Some(format!(
                "{}({})",
                if op == '|' { "any" } else { "all" },
                parts.join(", ")
            ))
        }
    }
    let mut rest = input;
    let result = format!("cfg({})", group(&mut rest, '|', 0)?);
    if !rest.trim().is_empty() {
        return None;
    }
    result.parse::<CfgExpr>().ok().map(|cfg| cfg.to_string())
}
