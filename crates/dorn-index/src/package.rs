use std::collections::BTreeMap;

use dorn_core::{Digest, PackageName, SourceId, Target, Version, VersionReq, cfg::CfgExpr};
use dorn_recipe::Recipe;
use serde::{Deserialize, Serialize};

use crate::{
    Error, PACKAGE_INDEX_DIR, encode, lowercase_hex, parse, strictly_sorted, validate_version,
    verify_blob, web_url,
};

pub fn package_index_path(name: &PackageName) -> String {
    format!("{PACKAGE_INDEX_DIR}/{name}.json")
}

pub fn release_dir(name: &PackageName, version: &Version) -> String {
    let id = Digest::of(version.to_string().as_bytes()).hex();
    format!("packages/{name}/v-{id}")
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageIndex {
    pub schema: u32,
    pub name: PackageName,
    pub versions: Vec<Release>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: Version,
    pub yanked: bool,
    pub metadata: Metadata,
    pub source: SourcePin,
    pub dependencies: Vec<Dependency>,
    pub features: BTreeMap<String, Vec<String>>,
    pub build: Build,
    pub provenance: Provenance,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub license: String,
    pub homepage: Option<String>,
    pub language: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePin {
    pub url: String,
    pub blake3: Digest,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub strip_components: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub name: PackageName,
    pub source: Option<SourceId>,
    pub req: VersionReq,
    pub cfg: Option<CfgExpr>,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Autotools,
    Cmake,
    Meson,
    Msbuild,
    Recipe,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Autotools => "autotools",
            Self::Cmake => "cmake",
            Self::Meson => "meson",
            Self::Msbuild => "msbuild",
            Self::Recipe => "recipe",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub backend: Backend,
    pub options: BTreeMap<String, String>,
    pub recipe: Option<Digest>,
    pub patches: Vec<Digest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_subdir: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversionStatus {
    Native,
    Verified,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub ecosystem: String,
    pub upstream_url: Option<String>,
    pub upstream_ref: Option<String>,
    pub upstream_revision: Option<String>,
    pub importer_version: Option<Version>,
    pub status: ConversionStatus,
}

fn feature_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl PackageIndex {
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        parse(bytes, Self::validate)
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        encode(self)
    }

    pub fn digest(&self) -> Result<Digest, Error> {
        Ok(Digest::of(&self.canonical_bytes()?))
    }

    pub fn validate(&self) -> Result<(), Error> {
        validate_version(self.schema)?;
        if self.versions.is_empty()
            || !strictly_sorted(
                &self
                    .versions
                    .iter()
                    .map(|r| r.version.to_string())
                    .collect::<Vec<_>>(),
            )
        {
            return Err(Error::Invalid(
                "versions must be nonempty, sorted and unique",
            ));
        }
        self.versions.iter().try_for_each(Release::validate)
    }
}

impl Release {
    pub fn validate(&self) -> Result<(), Error> {
        let source = &self.source;
        if !web_url(&source.url, true)
            || (source.sha256.is_none() && source.sha512.is_none())
            || source
                .sha256
                .as_ref()
                .is_some_and(|s| !lowercase_hex(s, 64))
            || source
                .sha512
                .as_ref()
                .is_some_and(|s| !lowercase_hex(s, 128))
        {
            return Err(Error::Invalid("archive URL or upstream pin"));
        }
        if spdx::Expression::parse(&self.metadata.license).is_err()
            || self
                .metadata
                .homepage
                .as_ref()
                .is_some_and(|s| !web_url(s, false))
            || self
                .metadata
                .language
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.chars().any(char::is_control))
        {
            return Err(Error::Invalid("license, homepage or language"));
        }
        if (self.build.backend == Backend::Recipe) != self.build.recipe.is_some()
            || self.build.options.iter().any(|(key, value)| {
                key.is_empty() || key.chars().any(char::is_control) || value.contains('\0')
            })
            || self.build.patches.len() > 9999
        {
            return Err(Error::Invalid("build recipe, options or patch count"));
        }
        if self.build.source_subdir.as_deref().is_some_and(|path| {
            path.contains([':', '\\'])
                || path.chars().any(char::is_control)
                || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        }) {
            return Err(Error::Invalid("build source_subdir"));
        }
        let mut previous = None;
        for dep in &self.dependencies {
            let key = (
                &dep.name,
                dep.source.as_ref().map(ToString::to_string),
                dep.cfg.as_ref().map(ToString::to_string),
            );
            if previous.is_some_and(|p| p >= key)
                || dep.source.as_ref().is_some_and(|s| {
                    !matches!(s, SourceId::Registry { .. })
                        || !s
                            .to_string()
                            .parse::<SourceId>()
                            .is_ok_and(|parsed| &parsed == s)
                })
                || !strictly_sorted(&dep.features)
                || !dep.features.iter().all(|s| feature_name(s))
            {
                return Err(Error::Invalid("dependency key, source or features"));
            }
            previous = Some(key);
        }
        for (feature, enables) in &self.features {
            if !feature_name(feature)
                || !strictly_sorted(enables)
                || enables.iter().any(|item| {
                    if let Some(name) = item.strip_prefix("dep:") {
                        !name.parse::<PackageName>().is_ok_and(|name| {
                            self.dependencies
                                .iter()
                                .any(|dep| dep.optional && dep.name == name)
                        })
                    } else {
                        item != "default" && !self.features.contains_key(item)
                    }
                })
            {
                return Err(Error::Invalid("feature name or implication"));
            }
        }
        self.provenance.validate()
    }

    /// Authenticate and parse a recipe v1 blob, then check its release and source identity.
    pub fn verify_recipe(&self, name: &PackageName, bytes: &[u8]) -> Result<Recipe, Error> {
        self.validate()?;
        let digest = self
            .build
            .recipe
            .as_ref()
            .ok_or(Error::Invalid("no sidecar recipe"))?;
        verify_blob(bytes, digest)?;
        let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid("recipe is not UTF-8"))?;
        let recipe = Recipe::from_str(text)?;
        let data = recipe.for_target(&Target::TIER1[0]);
        if &data.package.name != name
            || data.package.version != self.version
            || data.source.url != self.source.url
            || data.source.checksum != self.source.blake3
            || data.source.strip_components != self.source.strip_components
            || data.source.patches.len() != self.build.patches.len()
            || data
                .source
                .patches
                .iter()
                .zip(&self.build.patches)
                .enumerate()
                .any(|(i, (patch, digest))| {
                    patch.path != format!("patches/{:04}.patch", i + 1) || &patch.checksum != digest
                })
        {
            return Err(Error::Invalid(
                "recipe identity, source or patches do not match release",
            ));
        }
        Ok(recipe)
    }
}

impl Provenance {
    pub fn validate(&self) -> Result<(), Error> {
        let valid = match self.status {
            ConversionStatus::Native => {
                self.ecosystem == "dorn"
                    && self.upstream_url.is_none()
                    && self.upstream_ref.is_none()
                    && self.upstream_revision.is_none()
                    && self.importer_version.is_none()
            }
            ConversionStatus::Verified => {
                self.ecosystem != "dorn"
                    && self
                        .ecosystem
                        .parse::<PackageName>()
                        .is_ok_and(|name| name.namespace().is_none())
                    && self
                        .upstream_url
                        .as_ref()
                        .is_some_and(|s| web_url(s, false))
                    && [&self.upstream_ref, &self.upstream_revision]
                        .iter()
                        .all(|value| {
                            value.as_ref().is_some_and(|s| {
                                !s.is_empty()
                                    && !s.chars().any(|c| c.is_control() || c.is_whitespace())
                            })
                        })
                    && self.importer_version.is_some()
            }
        };
        if valid {
            Ok(())
        } else {
            Err(Error::Invalid("conversion provenance"))
        }
    }
}
