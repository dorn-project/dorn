//! Static reader for conda-forge meta.yaml recipes. Does not run Jinja or build scripts.

use std::{collections::BTreeMap, fmt::Write as _};

use serde_yaml_ng::Value;

use crate::{
    arch::{Recipe, Source, dependency_names, tool_backend},
    model::github_slug,
};

pub(crate) fn parse_conda_forge(text: &str) -> Result<Recipe, String> {
    // shortcut: literal Jinja substitutions only, use declarative recipe.yaml for richer templates.
    let mut vars: BTreeMap<&str, &str> = BTreeMap::new();
    let mut yaml = String::new();
    let mut section = "";
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(expr) = trimmed
            .strip_prefix("{%")
            .and_then(|s| s.strip_suffix("%}"))
        {
            let (name, value) = expr
                .trim()
                .strip_prefix("set ")
                .and_then(|expr| expr.split_once('='))
                .ok_or("unsupported Jinja control statement")?;
            let value = value.trim();
            let value = ['"', '\'']
                .into_iter()
                .find_map(|q| value.strip_prefix(q).and_then(|s| s.strip_suffix(q)))
                .unwrap_or(value);
            if vars.insert(name.trim(), value).is_some() {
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
        if line.contains("{%") || line.contains("{#") {
            return Err("unsupported Jinja template tag".into());
        }
        if line.contains("# [") {
            if matches!(section, "package" | "source") {
                return Err("selector-dependent package or source".into());
            }
            continue;
        }
        let mut rest = line;
        while let Some((before, expr)) = rest.split_once("{{") {
            yaml.push_str(before);
            let (expr, after) = expr.split_once("}}").ok_or("unclosed Jinja expression")?;
            let value = match expr.trim() {
                "compiler('c')" | "compiler(\"c\")" => "__DORN_CC__",
                "compiler('cxx')" | "compiler(\"cxx\")" => "__DORN_CXX__",
                key => match vars.get(key).copied().filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                }) {
                    Some(value) => value,
                    None if matches!(section, "package" | "source") => {
                        return Err("nonliteral Jinja package or source value".into());
                    }
                    None => "__DORN_DYNAMIC__",
                },
            };
            yaml.push_str(value);
            rest = after;
        }
        writeln!(yaml, "{rest}").expect("writing to a String cannot fail");
    }
    let recipe: Value =
        serde_yaml_ng::from_str(&yaml).map_err(|e| format!("invalid meta.yaml: {e}"))?;
    let required = |value: &Value| match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err("missing package name or version"),
    };
    let name = required(&recipe["package"]["name"])?;
    let version = required(&recipe["package"]["version"])?;
    let homepage = recipe["about"]["dev_url"]
        .as_str()
        .or_else(|| recipe["about"]["home"].as_str());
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
        .filter_map(|url| Source::new(url, source["sha256"].as_str(), None).ok())
        .max_by_key(|source| upstream.is_some() && github_slug(&source.url) == upstream)
        .ok_or("no pinned HTTPS conda source archive")?;
    let requirements = &recipe["requirements"];
    let items = |key: &str| {
        requirements[key]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|item| !item.starts_with("__DORN_"))
    };
    let build = requirements["build"].as_sequence().into_iter().flatten();
    let mut language = None;
    for item in build.filter_map(Value::as_str) {
        match item {
            "__DORN_CC__" if language.is_none() => language = Some("c".into()),
            "__DORN_CXX__" => language = Some("c++".into()),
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
        backend: tool_backend(&dependency_names(items("build"))),
        language,
        dependencies: dependency_names(items("host").chain(items("run"))),
    })
}
