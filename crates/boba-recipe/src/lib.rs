//! Parses declarative build recipes for the future boba-native backend. Does not execute them.
//!
//! Escape-hatch steps are opt-in: run direct argv with no network and only declared inputs.
//! Any recipe with steps is non-hermetic; execution must record that in cache metadata.

use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
};

use boba_core::{Digest, PackageName, SourceId, Target, Version, cfg::CfgExpr};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid recipe: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("{0}")]
    Invalid(String),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "RecipeData")]
pub struct Recipe(RecipeData);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipeData {
    recipe: u32,
    package: Package,
    source: Source,
    #[serde(default)]
    library: Vec<Library>,
    #[serde(default)]
    executable: Vec<Executable>,
    #[serde(default)]
    install: Vec<Install>,
    #[serde(default, deserialize_with = "target_overrides")]
    target: BTreeMap<CfgExpr, Overrides>,
    #[serde(default)]
    step: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: PackageName,
    pub version: Version,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Source {
    pub url: String,
    pub checksum: Digest,
    #[serde(default)]
    pub strip_components: u32,
    #[serde(default)]
    pub patches: Vec<Patch>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    pub path: String,
    pub checksum: Digest,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum LibraryKind {
    Static,
    Shared,
    HeaderOnly,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Library {
    pub name: String,
    pub kind: LibraryKind,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub public_include_dirs: Vec<String>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub defines: BTreeMap<String, String>,
    #[serde(default)]
    pub link: Vec<String>,
    pub c_standard: Option<String>,
    pub cxx_standard: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Executable {
    pub name: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub include_dirs: Vec<String>,
    #[serde(default)]
    pub defines: BTreeMap<String, String>,
    #[serde(default)]
    pub link: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub cfg: Option<CfgExpr>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Overrides {
    #[serde(default)]
    library: Vec<LibraryAddition>,
    #[serde(default)]
    executable: Vec<Executable>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct LibraryAddition {
    name: String,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    public_include_dirs: Vec<String>,
    #[serde(default)]
    include_dirs: Vec<String>,
    #[serde(default)]
    defines: BTreeMap<String, String>,
    #[serde(default)]
    link: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ResolvedRecipe {
    pub package: Package,
    pub source: Source,
    pub libraries: Vec<Library>,
    pub executables: Vec<Executable>,
    pub install: Vec<Install>,
    pub steps: Vec<Step>,
    pub hermetic: bool,
}

fn target_overrides<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<CfgExpr, Overrides>, D::Error> {
    let mut targets = BTreeMap::new();
    for (condition, overrides) in BTreeMap::<String, Overrides>::deserialize(deserializer)? {
        let condition = condition
            .parse::<CfgExpr>()
            .map_err(serde::de::Error::custom)?;
        if targets.insert(condition.clone(), overrides).is_some() {
            return Err(serde::de::Error::custom(format_args!(
                "duplicate target condition: {condition}"
            )));
        }
    }
    Ok(targets)
}

fn validate_paths<'a>(paths: impl IntoIterator<Item = &'a String>) -> Result<(), Error> {
    for path in paths {
        if path == "." {
            return Err(Error::Invalid(
                "recipe paths must name a file or directory below the root".into(),
            ));
        }
        SourceId::path(path).map_err(|error| Error::Invalid(error.to_string()))?;
    }
    Ok(())
}

fn unique_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<BTreeSet<&'a str>, Error> {
    let mut seen = BTreeSet::new();
    for name in names {
        if name.trim().is_empty() {
            return Err(Error::Invalid("target name must not be empty".into()));
        }
        if !seen.insert(name) {
            return Err(Error::Invalid(format!("duplicate target name '{name}'")));
        }
    }
    Ok(seen)
}

impl TryFrom<RecipeData> for Recipe {
    type Error = Error;

    fn try_from(data: RecipeData) -> Result<Self, Error> {
        if data.recipe != 1 {
            return Err(Error::Invalid(format!(
                "unsupported recipe version {}",
                data.recipe
            )));
        }
        if data.source.url.is_empty() || data.source.url.chars().any(char::is_whitespace) {
            return Err(Error::Invalid(
                "source URL must be nonempty and have no whitespace".into(),
            ));
        }
        validate_paths(data.source.patches.iter().map(|patch| &patch.path))?;
        unique_names(
            data.library
                .iter()
                .map(|lib| lib.name.as_str())
                .chain(data.executable.iter().map(|exe| exe.name.as_str())),
        )?;
        for lib in &data.library {
            validate_paths(
                lib.sources
                    .iter()
                    .chain(&lib.public_include_dirs)
                    .chain(&lib.include_dirs),
            )?;
        }
        for exe in &data.executable {
            validate_paths(exe.sources.iter().chain(&exe.include_dirs))?;
        }
        for entry in &data.install {
            validate_paths([&entry.from, &entry.to])?;
        }
        for (condition, overrides) in &data.target {
            unique_names(
                overrides
                    .library
                    .iter()
                    .map(|lib| lib.name.as_str())
                    .chain(overrides.executable.iter().map(|exe| exe.name.as_str())),
            )?;
            for lib in &overrides.library {
                if !data.library.iter().any(|base| base.name == lib.name) {
                    return Err(Error::Invalid(format!(
                        "{condition}: unknown library '{}'",
                        lib.name
                    )));
                }
                validate_paths(
                    lib.sources
                        .iter()
                        .chain(&lib.public_include_dirs)
                        .chain(&lib.include_dirs),
                )?;
            }
            for exe in &overrides.executable {
                if !data.executable.iter().any(|base| base.name == exe.name) {
                    return Err(Error::Invalid(format!(
                        "{condition}: unknown executable '{}'",
                        exe.name
                    )));
                }
                validate_paths(exe.sources.iter().chain(&exe.include_dirs))?;
            }
        }
        if data.step.iter().any(|step| {
            step.program.trim().is_empty() || step.program.chars().any(char::is_control)
        }) {
            return Err(Error::Invalid(
                "step program must be a nonempty executable name or path".into(),
            ));
        }
        Ok(Self(data))
    }
}

impl FromStr for Recipe {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self, Error> {
        Ok(toml::from_str(input)?)
    }
}

impl Recipe {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &str) -> Result<Self, Error> {
        input.parse()
    }

    /// Declaring any escape-hatch step makes the recipe non-hermetic on every target.
    pub fn hermetic(&self) -> bool {
        self.0.step.is_empty()
    }

    /// Append matching additions in normalized condition order. Later definitions of
    /// the same macro name take precedence; vector entries retain their declaration order.
    pub fn for_target(&self, target: &Target) -> ResolvedRecipe {
        let data = &self.0;
        let mut libraries = data.library.clone();
        let mut executables = data.executable.clone();
        for (condition, overrides) in &data.target {
            if !condition.eval(target) {
                continue;
            }
            for addition in &overrides.library {
                if let Some(lib) = libraries.iter_mut().find(|lib| lib.name == addition.name) {
                    lib.sources.extend(addition.sources.iter().cloned());
                    lib.public_include_dirs
                        .extend(addition.public_include_dirs.iter().cloned());
                    lib.include_dirs
                        .extend(addition.include_dirs.iter().cloned());
                    lib.defines.extend(addition.defines.clone());
                    lib.link.extend(addition.link.iter().cloned());
                }
            }
            for addition in &overrides.executable {
                if let Some(exe) = executables.iter_mut().find(|exe| exe.name == addition.name) {
                    exe.sources.extend(addition.sources.iter().cloned());
                    exe.include_dirs
                        .extend(addition.include_dirs.iter().cloned());
                    exe.defines.extend(addition.defines.clone());
                    exe.link.extend(addition.link.iter().cloned());
                }
            }
        }
        ResolvedRecipe {
            package: data.package.clone(),
            source: data.source.clone(),
            libraries,
            executables,
            install: data.install.clone(),
            steps: data
                .step
                .iter()
                .filter(|step| step.cfg.as_ref().is_none_or(|cfg| cfg.eval(target)))
                .cloned()
                .collect(),
            hermetic: self.hermetic(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZLIB: &str = r#"
recipe = 1
[package]
name = "madler/zlib"
version = "1.3.1"

[source]
url = "https://example.org/zlib.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
strip-components = 1
patches = [{ path = "patches/fix.patch", checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262" }]

[[library]]
name = "z"
kind = "static"
sources = ["src/**/*.c"]
public-include-dirs = ["include"]
include-dirs = ["src"]
defines = { MODE = "portable" }
link = ["external-lib"]
c-standard = "99"

[[executable]]
name = "example"
sources = ["examples/sample.c"]
link = ["z"]

[[install]]
from = "include/zlib.h"
to = "include/zlib.h"

[[target.'cfg(windows)'.library]]
name = "z"
sources = ["port/win.c"]
defines = { MODE = "windows", WIN32 = "1" }

[[target.'cfg(windows)'.executable]]
name = "example"
link = ["win-system-lib"]
"#;

    #[test]
    fn parses_and_projects_declarative_recipe_for_each_target() {
        let recipe = Recipe::from_str(ZLIB).unwrap();
        let linux = recipe.for_target(&"x86_64-linux-gnu".parse().unwrap());
        let windows = recipe.for_target(&"aarch64-windows-msvc".parse().unwrap());
        assert_eq!(linux.package.name.to_string(), "madler/zlib");
        assert_eq!(linux.source.strip_components, 1);
        assert_eq!(linux.source.patches[0].path, "patches/fix.patch");
        assert_eq!(linux.libraries[0].kind, LibraryKind::Static);
        assert_eq!(linux.libraries[0].sources, ["src/**/*.c"]);
        assert_eq!(linux.libraries[0].defines["MODE"], "portable");
        assert_eq!(windows.libraries[0].sources, ["src/**/*.c", "port/win.c"]);
        assert_eq!(windows.libraries[0].defines["MODE"], "windows");
        assert_eq!(windows.libraries[0].defines["WIN32"], "1");
        assert_eq!(windows.executables[0].link, ["z", "win-system-lib"]);
        assert_eq!(windows.install[0].to, "include/zlib.h");
        assert!(recipe.hermetic() && linux.hermetic && windows.hermetic);
    }

    #[test]
    fn steps_are_argv_only_target_filtered_and_nonhermetic() {
        let recipe = Recipe::from_str(&format!("{ZLIB}\n[[step]]\nprogram = 'generator'\nargs = ['--flag', 'two words']\nenv = {{ MODE = '1' }}\ncfg = 'cfg(windows)'")).unwrap();
        assert!(!recipe.hermetic());
        let linux = recipe.for_target(&"x86_64-linux-gnu".parse().unwrap());
        let windows = recipe.for_target(&"x86_64-windows-msvc".parse().unwrap());
        assert!(linux.steps.is_empty() && !linux.hermetic);
        assert_eq!(windows.steps[0].args, ["--flag", "two words"]);
        assert_eq!(windows.steps[0].env["MODE"], "1");
        assert!(!windows.hermetic);
        let shell = format!("{ZLIB}\n[[step]]\nprogram = 'generator'\nargs = '--flag two words'");
        assert!(Recipe::from_str(&shell).is_err());
    }

    #[test]
    fn rejects_invalid_paths_names_conditions_and_fields() {
        for bad in [
            ZLIB.replace("recipe = 1", "recipe = 2"),
            ZLIB.replace("patches/fix.patch", "../fix.patch"),
            ZLIB.replace("include/zlib.h", "C:/include/zlib.h"),
            ZLIB.replace("src/**/*.c", "/src/foo.c"),
            ZLIB.replace("name = \"example\"", "name = \"z\""),
            ZLIB.replace("name = \"z\"\nsources", "name = \"unknown\"\nsources"),
            ZLIB.replace("cfg(windows)", "cfg(typo)"),
            ZLIB.replace("c-standard", "unknown-field"),
            format!("{ZLIB}\n[[step]]\ncommand = 'echo unsafe'"),
            String::new(),
        ] {
            assert!(Recipe::from_str(&bad).is_err(), "{bad}");
        }
    }
}
