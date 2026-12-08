//! Static reader for Alpine APKBUILD metadata. Never sources the file.

use std::{collections::BTreeMap, path::Path};

use dorn_index::Backend;

use crate::{
    arch::{
        Recipe, Scan, Source, archive_source, dependency_names, reject_other_language, tool_backend,
    },
    model::{Ecosystem, QuarantineEntry, RawCandidate},
};

/// Scan a pinned Alpine aports checkout with `<repository>/<package>/APKBUILD` files
/// (typically `main`, `community` and `testing`), or a snapshot containing those files.
pub fn scan_alpine(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    Scan::new(
        root,
        Ecosystem::Alpine,
        upstream_url,
        upstream_revision,
        candidates,
        quarantine,
    )
    .read_recipes(
        |path| path.file_name().is_some_and(|name| name == "APKBUILD"),
        |_, text| parse_alpine(text),
    )
}

pub(crate) fn parse_alpine(text: &str) -> Result<Recipe, String> {
    let fields = ShellFields::new(text);
    let name = fields.scalar("pkgname")?;
    let version = fields.scalar("pkgver")?;
    let sources = fields.words("source")?;
    let sums = fields.words("sha512sums")?;
    if sums.len() % 2 != 0 {
        return Err("invalid APKBUILD sha512sums pairs".into());
    }
    let mut archives = sources.iter().filter_map(|source| {
        let (alias, url) = source.split_once("::").unwrap_or(("", source));
        let filename = url.split('?').next()?.rsplit('/').next()?;
        let filename = if alias.is_empty() { filename } else { alias };
        archive_source(url).then_some((filename, url))
    });
    let (filename, url) = archives.next().ok_or("no supported upstream archive")?;
    if archives.next().is_some() {
        return Err("multiple source archives".into());
    }
    let hashes: Vec<_> = sums
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|pair| pair[1] == filename)
        .collect();
    let [hash] = hashes.as_slice() else {
        return Err("archive has no unique APKBUILD SHA-512 pin".into());
    };
    let dependencies = fields.words("depends")?;
    let tools = fields.words("makedepends")?;
    reject_other_language(&name, &dependency_names(tools.iter().map(String::as_str)))?;
    Ok(Recipe {
        name,
        version,
        license: fields.expanded("license").ok(),
        homepage: fields.scalar("url").ok(),
        source: Source::new(url, [None, None, Some(&hash[0])], false)?,
        backend: shell_backend(text, &tools),
        language: None,
        dependencies: dependency_names(dependencies.iter().map(String::as_str)),
    })
}

pub(crate) fn shell_backend(text: &str, tools: &[String]) -> Option<Backend> {
    let mut tools = dependency_names(tools.iter().map(String::as_str));
    if text.lines().any(|line| {
        let line = line.trim();
        line.split_whitespace()
            .any(|w| w == "./configure" || w.ends_with("/configure\""))
            && !line.starts_with('#')
    }) {
        tools.insert("autoconf".into());
    }
    tool_backend(&tools)
}

// shortcut: simple shell assignments and literal variable references only, use declarative metadata for dynamic recipes.
pub(crate) struct ShellFields<'a>(BTreeMap<&'a str, Option<&'a str>>);

impl<'a> ShellFields<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut fields = BTreeMap::new();
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find('\n').unwrap_or(rest.len());
            if let Some((key, _)) = rest[..end]
                .split_once('=')
                .filter(|(key, _)| identifier(key))
            {
                let value = &rest[key.len() + 1..];
                if let Some(end) = assignment_end(value) {
                    fields
                        .entry(key)
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(value[..end].trim()));
                    rest = value.get(end + 1..).unwrap_or("");
                    continue;
                }
                fields.insert(key, None);
            }
            rest = rest.get(end + 1..).unwrap_or("");
        }
        Self(fields)
    }

    pub fn scalar(&self, key: &str) -> Result<String, String> {
        let value = self.expanded(key)?;
        if value.is_empty() || value.contains(char::is_whitespace) {
            return Err(format!("expected one static {key} value"));
        }
        Ok(value)
    }

    pub fn keys(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.0.keys().copied()
    }

    pub fn with_variable(mut self, key: &'a str, value: &'a str) -> Self {
        self.0.entry(key).or_insert(Some(value));
        self
    }

    pub fn expanded(&self, key: &str) -> Result<String, String> {
        let value = self
            .0
            .get(key)
            .copied()
            .flatten()
            .ok_or_else(|| format!("missing or ambiguous {key}"))?;
        self.expand(value, 0)
            .ok_or_else(|| format!("unsupported dynamic {key}"))
    }

    pub fn words(&self, key: &str) -> Result<Vec<String>, String> {
        if !self.0.contains_key(key) {
            return Ok(Vec::new());
        }
        let expanded = self.expanded(key)?;
        Ok(expanded
            .split_whitespace()
            .flat_map(|word| {
                if let Some(base) = word.strip_suffix("{,.asc}") {
                    vec![base.to_owned(), format!("{base}.asc")]
                } else {
                    vec![word.to_owned()]
                }
            })
            .collect())
    }

    fn expand(&self, input: &str, depth: usize) -> Option<String> {
        if depth >= 8 {
            return None;
        }
        let input = if depth == 0 {
            input
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(input)
        } else {
            input
        };
        let mut rest = input;
        let mut quote = None;
        let mut out = String::new();
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match (c, quote) {
                (c, Some(q)) if c == q => quote = None,
                (c, None) if c == '\'' || c == '"' => quote = Some(c),
                ('#', None) if out.chars().last().is_none_or(char::is_whitespace) => {
                    rest = rest.find('\n').map_or("", |i| &rest[i..]);
                }
                ('\\', None | Some('"')) if rest.starts_with('\n') => rest = &rest[1..],
                ('$', None | Some('"')) => {
                    let (key, tail) = if let Some(braced) = rest.strip_prefix('{') {
                        braced.split_once('}')?
                    } else {
                        let end = rest
                            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .unwrap_or(rest.len());
                        rest.split_at(end)
                    };
                    if !identifier(key) {
                        return None;
                    }
                    let val = self.0.get(key).copied().flatten()?;
                    let val = self.expand(val, depth + 1)?;
                    if val.is_empty() || val.contains(char::is_whitespace) {
                        return None;
                    }
                    out.push_str(&val);
                    rest = tail;
                }
                ('`' | '\\', None | Some('"'))
                | (';' | '|' | '&' | '<' | '>' | '(' | ')', None) => {
                    return None;
                }
                _ => out.push(c),
            }
        }
        quote.is_none().then_some(out)
    }
}

fn identifier(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn assignment_end(value: &str) -> Option<usize> {
    let mut quote = None;
    let mut array = false;
    let mut comment = false;
    let mut escaped = false;
    for (i, c) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\n' {
            if !array && quote.is_none() {
                return Some(i);
            }
            comment = false;
        }
        if comment {
            continue;
        }
        match (c, quote) {
            (c, Some(q)) if c == q => quote = None,
            ('\'' | '"', None) => quote = Some(c),
            ('\\', None | Some('"')) => escaped = true,
            ('#', None) if i == 0 || value[..i].chars().last().is_some_and(char::is_whitespace) => {
                if !array {
                    return Some(value[i..].find('\n').map_or(value.len(), |end| i + end));
                }
                comment = true;
            }
            ('(', None) if i == 0 => array = true,
            (')', None) => array = false,
            _ => {}
        }
    }
    (quote.is_none() && !array).then_some(value.len())
}
