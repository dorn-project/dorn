//! Static reader for conda-forge recipes. Does not run Jinja or build scripts.

use std::{collections::BTreeMap, fmt::Write as _, path::Path};

use serde_yaml_ng::Value;

use crate::{
    arch::{Recipe, Scan, Source, dependency_names, tool_backend},
    model::{Ecosystem, QuarantineEntry, RawCandidate, github_slug},
};

/// Scan a pinned feedstock checkout, or a directory of pinned feedstock checkouts.
/// Each contains `recipe/recipe.yaml` (preferred) or `recipe/meta.yaml`, not binary repodata.
pub fn scan_conda_forge(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    Scan::new(
        root,
        Ecosystem::CondaForge,
        upstream_url,
        upstream_revision,
        candidates,
        quarantine,
    )
    .read_recipes(
        |path| {
            path.parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "recipe")
                && path.file_name().is_some_and(|name| {
                    name == "recipe.yaml"
                        || (name == "meta.yaml" && !path.with_file_name("recipe.yaml").exists())
                })
        },
        |path, text| parse_conda_forge(text, path.file_name().is_some_and(|n| n == "recipe.yaml")),
    )
}

fn parse_conda_forge(text: &str, v1: bool) -> Result<Recipe, String> {
    // shortcut: literal substitutions only, extend when additional static expressions are needed.
    let mut vars: BTreeMap<&str, &str> = BTreeMap::new();
    let mut yaml = String::new();
    let mut section = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(expr) = (!v1)
            .then_some(trimmed)
            .and_then(|s| s.strip_prefix("{%").and_then(|s| s.strip_suffix("%}")))
        {
            let (name, value) = expr
                .trim()
                .strip_prefix("set ")
                .and_then(|expr| expr.split_once('='))
                .ok_or("unsupported Jinja control statement")?;
            if vars
                .insert(name.trim(), literal(value).unwrap_or(""))
                .is_some()
            {
                return Err("duplicate Jinja variable".into());
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if line == line.trim_start() {
            section = line.split_once(':').map_or("", |(key, _)| key);
        }
        let version_line =
            matches!(section, "package" | "recipe") && trimmed.starts_with("version:");
        let rendered_start = yaml.len();
        if v1 && section == "context" {
            if let Some((key, value)) = (line != trimmed)
                .then_some(trimmed)
                .and_then(|s| s.split_once(':'))
            {
                if vars
                    .insert(key.trim(), literal(value).unwrap_or(""))
                    .is_some()
                {
                    return Err("duplicate recipe.yaml context value".into());
                }
            }
            continue;
        }
        if line.contains("{%") || line.contains("{#") {
            return Err("unsupported Jinja template tag".into());
        }
        if line.contains("# [") {
            if matches!(section, "package" | "recipe" | "source") {
                return Err("selector-dependent package or source".into());
            }
            continue;
        }
        let mut rest = line;
        let opening = if v1 { "${{" } else { "{{" };
        while let Some((before, expr)) = rest.split_once(opening) {
            yaml.push_str(before);
            let (expr, after) = expr.split_once("}}").ok_or("unclosed Jinja expression")?;
            let value = match expr.trim() {
                "compiler('c')" | "compiler(\"c\")" => "__DORN_CC__",
                "compiler('cxx')" | "compiler(\"cxx\")" => "__DORN_CXX__",
                key => match vars.get(key).copied().filter(|s| {
                    !s.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                }) {
                    Some(value) => value,
                    None if matches!(section, "package" | "recipe" | "source") => {
                        return Err("nonliteral Jinja package or source value".into());
                    }
                    None => "__DORN_DYNAMIC__",
                },
            };
            yaml.push_str(value);
            rest = after;
        }
        yaml.push_str(rest);
        if version_line {
            let rendered = &yaml[rendered_start..];
            if let Some(raw) = rendered.trim_start().strip_prefix("version:") {
                let raw = raw.split(" #").next().unwrap_or(raw).trim();
                if let Some(version) = literal(raw) {
                    let version = version.to_owned();
                    let indent = rendered.len() - rendered.trim_start().len();
                    yaml.truncate(rendered_start + indent);
                    write!(yaml, "version: \"{version}\"")
                        .expect("writing to a String cannot fail");
                }
            }
        }
        yaml.push('\n');
    }
    let recipe: Value =
        serde_yaml_ng::from_str(&yaml).map_err(|e| format!("invalid conda recipe YAML: {e}"))?;
    let required = |value: &Value| match value {
        Value::String(s) => Ok(s.clone()),
        _ => Err("missing package name or version"),
    };
    let package = if v1 && recipe.get("recipe").is_some() {
        &recipe["recipe"]
    } else {
        &recipe["package"]
    };
    let name = required(&package["name"])?;
    let version = required(&package["version"])?;
    let homepage = recipe["about"]["dev_url"]
        .as_str()
        .or_else(|| recipe["about"]["repository"].as_str())
        .or_else(|| recipe["about"]["home"].as_str());
    if recipe["outputs"]
        .as_sequence()
        .is_some_and(|outputs| outputs.iter().any(|output| !output["source"].is_null()))
    {
        return Err("output-specific conda sources are unsupported".into());
    }
    let source = match &recipe["source"] {
        Value::Mapping(_) => &recipe["source"],
        Value::Sequence(sources) if sources.len() == 1 => &sources[0],
        _ => return Err("expected a single conda source archive".into()),
    };
    let urls: Vec<_> = match &source["url"] {
        Value::String(url) => vec![url.as_str()],
        Value::Sequence(urls) => urls.iter().filter_map(Value::as_str).collect(),
        _ => return Err("missing conda source URL".into()),
    };
    let upstream = homepage.and_then(github_slug);
    let source = urls
        .into_iter()
        .filter(|url| !url.contains("__DORN_"))
        .map(|url| Source::new(url, [None, source["sha256"].as_str(), None], false))
        .max_by_key(|source| {
            source.as_ref().ok().map(|source| {
                (
                    source.url.starts_with("https://"),
                    upstream.is_some() && github_slug(&source.url) == upstream,
                )
            })
        })
        .ok_or("no literal pinned conda source archive")??;
    let requirements = std::iter::once(&recipe["requirements"]).chain(
        recipe["outputs"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter(|out| {
                out["package"]["name"]
                    .as_str()
                    .or_else(|| out["name"].as_str())
                    == Some(&name)
            })
            .map(|out| &out["requirements"]),
    );
    let items = |keys: &[&str]| {
        keys.iter()
            .flat_map(|&key| {
                requirements.clone().flat_map(move |req| {
                    req[key]
                        .as_sequence()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                })
            })
            .collect::<Vec<_>>()
    };
    let build = items(&["build"]);
    let deps = dependency_names(
        items(&["host", "run"])
            .into_iter()
            .filter(|item| !item.contains("__DORN_")),
    );
    if ["python", "python_abi", "r-base", "nodejs"]
        .iter()
        .any(|dep| deps.contains(*dep))
    {
        return Err("conda recipe depends on a non-C/C++ language runtime".into());
    }
    let mut language = None;
    for item in build.iter().copied() {
        match item {
            "__DORN_CC__" if language.is_none() => language = Some("c".into()),
            "__DORN_CXX__" => language = Some("cpp".into()),
            _ => {}
        }
    }
    if language.is_none() {
        return Err("no unconditional C or C++ compiler in build requirements".into());
    }
    Ok(Recipe {
        name,
        version,
        license: recipe["about"]["license"].as_str().map(str::to_owned),
        homepage: homepage.map(str::to_owned),
        source,
        backend: tool_backend(&dependency_names(
            build.into_iter().filter(|item| !item.contains("__DORN_")),
        )),
        language,
        dependencies: deps,
    })
}

fn literal(raw: &str) -> Option<&str> {
    let raw = raw.trim();
    let raw = ['"', '\'']
        .into_iter()
        .find_map(|q| raw.strip_prefix(q).and_then(|s| s.strip_suffix(q)))
        .unwrap_or(raw);
    (!raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)))
    .then_some(raw)
}
