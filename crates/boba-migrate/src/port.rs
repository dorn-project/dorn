use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

use boba_core::{Digest, PackageName};
use serde::Deserialize;
use sha2::{Sha256, Sha512};
use toml::{Table, Value};
use url::Url;

use crate::{Ecosystem, Error, Import, Output, conan, project::Dependency, string, table, vcpkg};

pub(crate) struct Port {
    pub name: PackageName,
    pub versions: Vec<Release>,
    pub deps: Vec<Dependency>,
    pub backend: Option<&'static str>,
    pub options: Table,
}

pub(crate) struct Release {
    pub version: semver::Version,
    pub url: String,
    pub checksum: String,
    pub sha512: bool,
    pub filename: Option<String>,
}

pub(crate) fn convert(
    import: &mut Import,
    path: &Path,
    fetch: bool,
    batch: bool,
) -> Result<Vec<(String, Output)>, Error> {
    let port = match import.ecosystem {
        Ecosystem::Conan => conan_port(import, path)?,
        Ecosystem::Vcpkg => vcpkg_port(
            import,
            &fs::read_to_string(path)?,
            &fs::read_to_string(path.with_file_name("portfile.cmake"))?,
        )?,
    };
    let mut files = Vec::new();
    let mut entries = Vec::new();
    let mut archives = Vec::new();
    let mut skipped = None;
    for release in port.versions {
        let url = https(&release.url)?;
        if let Some(ext) = archive_extension(release.filename.as_deref().unwrap_or(url.path())) {
            archives.push((release, url, ext));
        } else {
            let reason = format!(
                "{}: unsupported source archive format (expected .zip, .tar.gz, or .tgz): {url}",
                release.version
            );
            import.warn(format!("skipped release {reason}"));
            skipped = Some(reason);
        }
    }
    let Some((latest, _, _)) = archives.last() else {
        return Err(Error::UnsupportedRecipe(
            skipped.unwrap_or_else(|| "no convertible source versions".into()),
        ));
    };
    let draft = |file: &str| {
        if batch {
            format!("drafts/{}/{file}", port.name)
        } else {
            file.to_owned()
        }
    };
    if port.backend.is_none() {
        import.warn("TODO: describe native library/executable sources, compile settings and install rules in recipe.toml");
        let recipe = table([
            ("recipe", Value::Integer(1)),
            (
                "package",
                Value::Table(table([
                    ("name", string(&port.name)),
                    ("version", string(&latest.version)),
                ])),
            ),
            (
                "source",
                Value::Table(table([("url", string(&latest.url))])),
            ),
        ]);
        files.push((draft("recipe.toml"), Output::Text(format!(
            "# TODO: add the BLAKE3 checksum, [[library]]/[[executable]] and [[install]] rules; embed this recipe in the archive.\n{recipe}"
        ))));
    }
    for (release, url, ext) in archives {
        import.warn(format!(
            "Review {} source: {}",
            release.version,
            url.as_str()
        ));
        let mut entry = table([
            ("version", string(&release.version)),
            ("archive", string(&url)),
        ]);
        if !release.sha512 {
            entry.insert("sha256".into(), string(&release.checksum));
        }
        let dependencies = port
            .deps
            .iter()
            .map(|dep| {
                let mut data = dep.data("req");
                data.insert("name".into(), string(&dep.name));
                if let Some(cfg) = &dep.cfg {
                    data.insert("cfg".into(), string(cfg));
                }
                Value::Table(data)
            })
            .collect::<Vec<_>>();
        if !dependencies.is_empty() {
            entry.insert("dependency".into(), Value::Array(dependencies));
        }
        entry.insert(
            "build".into(),
            Value::Table(table([
                ("backend", string(port.backend.unwrap_or("recipe"))),
                ("options", Value::Table(port.options.clone())),
            ])),
        );
        if fetch {
            let mut archive = tempfile::tempfile()?;
            let response = ureq::Agent::config_builder()
                .https_only(true)
                .timeout_global(Some(std::time::Duration::from_secs(120)))
                .build()
                .new_agent()
                .get(url.as_str())
                .call()
                .map_err(|error| Error::Invalid(format!("{url}: {error}")))?;
            let checksum =
                checked_copy(response.into_body().into_reader(), &mut archive, &release)?;
            let relative = format!(
                "archives/{}/{}-{}.{ext}",
                port.name,
                release.version,
                checksum.hex()
            );
            files.push((format!("registry/{relative}"), Output::Archive(archive)));
            entry.insert("archive".into(), string(relative));
            entry.insert("checksum".into(), string(checksum));
        } else {
            entry.insert("checksum-pending".into(), string("blake3"));
            if release.sha512 {
                entry.insert("sha512".into(), string(&release.checksum));
            }
        }
        entries.push(Value::Table(entry));
    }
    let index = table([("version", Value::Array(entries))]).to_string();
    if fetch && port.backend.is_some() {
        files.push((
            format!("registry/index/{}.toml", port.name),
            Output::Text(index),
        ));
    } else {
        if !fetch {
            import.warn("checksum-pending: run with --fetch in a new output directory to verify sources and derive BLAKE3");
        }
        files.push((draft("index-draft.toml"), Output::Text(index)));
    }
    Ok(files)
}

pub(crate) fn https(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).ok().filter(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
    });
    url.ok_or_else(|| {
        Error::Invalid("source must be an HTTPS URL without userinfo or fragment".into())
    })
}

fn checked_copy(
    mut source: impl Read,
    sink: &mut fs::File,
    release: &Release,
) -> Result<Digest, Error> {
    fn copy<H: sha2::Digest>(
        mut source: impl Read,
        sink: &mut fs::File,
    ) -> io::Result<(Digest, String)> {
        let mut hash = H::new();
        let reader = |buf: &mut [u8]| {
            let count = source.read(buf)?;
            hash.update(&buf[..count]);
            Ok(count)
        };
        struct Reader<F>(F);
        impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for Reader<F> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                (self.0)(buf)
            }
        }
        let digest = Digest::copy(Reader(reader), sink)?;
        Ok((
            digest,
            hash.finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ))
    }
    let (digest, actual) = if release.sha512 {
        copy::<Sha512>(&mut source, sink)?
    } else {
        copy::<Sha256>(&mut source, sink)?
    };
    if !actual.eq_ignore_ascii_case(&release.checksum) {
        return Err(Error::Invalid(format!(
            "{}: SHA-{} mismatch (expected {}, got {actual})",
            release.version,
            if release.sha512 { 512 } else { 256 },
            release.checksum
        )));
    }
    Ok(digest)
}

#[derive(Deserialize)]
pub(crate) struct ConanData {
    pub sources: BTreeMap<String, ConanSource>,
    #[serde(default)]
    pub patches: BTreeMap<String, serde_yaml_ng::Value>,
}

#[derive(Deserialize)]
pub(crate) struct ConanSource {
    pub url: ConanUrls,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum ConanUrls {
    Single(String),
    Mirrors(Vec<String>),
}

fn conan_port(import: &mut Import, path: &Path) -> Result<Port, Error> {
    let text = fs::read_to_string(path)?;
    let data: ConanData =
        serde_yaml_ng::from_str(&fs::read_to_string(path.with_file_name("conandata.yml"))?)?;
    let name = import.mapped(
        conan::attribute(&text, "name")
            .ok_or_else(|| Error::Invalid("missing literal Conan recipe name".into()))?,
    )?;
    let backend = conan::backend(&text);
    import.warn("Conan Python was not executed; review options, generators, toolchain and packaging behavior");
    let mut versions = BTreeMap::<semver::Version, (String, Release)>::new();
    let pin = conan::attribute(&text, "version");
    for (raw_version, source) in data.sources {
        let Some(version) = crate::numeric_semver(&raw_version) else {
            import.warn(format!(
                "skipped non-SemVer Conan recipe version {raw_version}"
            ));
            continue;
        };
        if !hex(&source.sha256, 64) {
            return Err(Error::Invalid(format!("{version}: invalid SHA-256")));
        }
        if data.patches.contains_key(&raw_version) {
            import.warn(format!("{version}: Conan patches were not applied"));
        }
        if pin.is_none_or(|pin| pin == raw_version) {
            if let Some((previous, _)) = versions.get(&version) {
                let discarded = if raw_version == version.to_string() {
                    previous
                } else {
                    &raw_version
                };
                import.warn(format!(
                    "skipped duplicate Conan source version {discarded:?} normalized to {version}"
                ));
                if discarded == &raw_version {
                    continue;
                }
            }
            let url = match source.url {
                ConanUrls::Single(url) => url,
                ConanUrls::Mirrors(urls) => {
                    let mut urls = urls.into_iter();
                    let first = urls.next().ok_or_else(|| {
                        Error::Invalid(format!("{version}: empty Conan source URL list"))
                    })?;
                    for mirror in urls {
                        let mirror = https(&mirror)?;
                        import.warn(format!("{version}: unused Conan source mirror: {mirror}"));
                    }
                    first
                }
            };
            let release = Release {
                version,
                url,
                checksum: source.sha256,
                sha512: false,
                filename: None,
            };
            versions.insert(release.version.clone(), (raw_version, release));
        }
    }
    Ok(Port {
        name,
        versions: versions.into_values().map(|(_, release)| release).collect(),
        deps: conan::dependencies(import, &text, true),
        backend,
        options: Table::new(),
    })
}

pub(crate) fn vcpkg_port(
    import: &mut Import,
    manifest: &str,
    portfile: &str,
) -> Result<Port, Error> {
    let meta: vcpkg::Metadata = serde_json::from_str(manifest)?;
    let old_name = meta
        .name
        .as_deref()
        .ok_or_else(|| Error::Invalid("missing vcpkg port name".into()))?;
    let name = import.mapped(old_name)?;
    let version = meta
        .version()
        .ok_or_else(|| Error::Invalid("vcpkg port requires a SemVer version".into()))?;
    let raw_version = meta.raw_version().expect("version was parsed");
    if raw_version != version.to_string() {
        import.warn(format!(
            "normalized vcpkg version {raw_version} to {version}"
        ));
    }
    if meta.port_version > 0 && !import.upstream {
        import.warn(format!(
            "port-version {} was not folded into the native version",
            meta.port_version
        ));
    }
    let text = portfile;
    let mut upstream = None;
    let mut distfile = None;
    let mut backend = None;
    let mut options = Table::new();
    let mut conditions = 0usize;
    let mut source_root = None;
    let commands = commands(text);
    let patches: std::collections::BTreeSet<_> = commands
        .iter()
        .filter_map(|(_, args)| {
            args.iter()
                .position(|arg| arg == "PATCHES")
                .map(|i| &args[i + 1..])
        })
        .flatten()
        .filter_map(|arg| arg.strip_prefix("${")?.strip_suffix('}'))
        .collect();
    for (command, args) in &commands {
        let get = |key| {
            args.iter()
                .position(|arg| arg == key)
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
        };
        match command.as_str() {
            "endif" | "endfunction" | "endforeach" | "endmacro" | "endwhile" => {
                conditions = conditions.saturating_sub(1);
            }
            "if" | "function" | "foreach" | "macro" | "while" => {
                conditions += 1;
                import.warn(format!(
                    "review conditional/dynamic portfile command {command}"
                ));
            }
            "vcpkg_from_github" | "vcpkg_download_distfile" if conditions == 0 => {
                let substitute = |value: &str| {
                    value
                        .replace("${VERSION}", raw_version)
                        .replace("${PORT}", old_name)
                };
                let url = if command == "vcpkg_from_github" {
                    get("REPO").zip(get("REF")).map(|(repo, reference)| {
                        format!(
                            "https://github.com/{}/archive/{}.tar.gz",
                            substitute(repo),
                            substitute(reference)
                        )
                    })
                } else {
                    get("URLS").map(substitute)
                };
                if command == "vcpkg_download_distfile"
                    && (args
                        .first()
                        .is_some_and(|var| patches.contains(var.as_str()))
                        || url
                            .as_deref()
                            .into_iter()
                            .chain(get("FILENAME"))
                            .any(|source| {
                                let path = source.split(['?', '#']).next().unwrap_or(source);
                                path.ends_with(".patch") || path.ends_with(".diff")
                            }))
                {
                    import.warn(format!(
                        "skipped patch download: {}",
                        url.as_deref().unwrap_or("<dynamic URL>")
                    ));
                    continue;
                }
                let checksum = get("SHA512").filter(|sum| hex(sum, 128));
                if let Some(release) =
                    url.filter(|url| !url.contains('$'))
                        .zip(checksum)
                        .map(|(url, checksum)| Release {
                            version: version.clone(),
                            url,
                            checksum: checksum.into(),
                            sha512: true,
                            filename: if command == "vcpkg_download_distfile" {
                                get("FILENAME").map(substitute)
                            } else {
                                None
                            },
                        })
                {
                    if command == "vcpkg_download_distfile"
                        && archive_extension(release.filename.as_deref().unwrap_or_else(|| {
                            release.url.split(['?', '#']).next().unwrap_or(&release.url)
                        }))
                        .is_none()
                    {
                        import.warn(format!("skipped unsupported distfile: {}", release.url));
                        continue;
                    }
                    let slot = if command == "vcpkg_from_github" {
                        &mut upstream
                    } else {
                        &mut distfile
                    };
                    if slot.is_some() {
                        import.warn(format!(
                            "ignoring additional source in {command}; review overlays and mirrors"
                        ));
                    } else {
                        if command == "vcpkg_from_github" {
                            source_root = get("OUT_SOURCE_PATH").map(|name| format!("${{{name}}}"));
                        }
                        *slot = Some(release);
                    }
                } else {
                    import.warn(format!("could not translate source in {command} (patch, non-archive, or dynamic source)"));
                }
                if get("PATCHES").is_some()
                    || (command == "vcpkg_download_distfile"
                        && get("URLS").is_some()
                        && args
                            .iter()
                            .filter(|arg| arg.starts_with("https://"))
                            .count()
                            > 1)
                {
                    import.warn(format!(
                        "review patches or mirrors in {command}; they were not imported"
                    ));
                }
            }
            "vcpkg_cmake_configure" | "vcpkg_configure_meson"
                if conditions == 0 && backend.is_none() =>
            {
                let kind = if command == "vcpkg_cmake_configure" {
                    "cmake"
                } else {
                    "meson"
                };
                backend = Some(kind);
                if let Some(path) =
                    get("SOURCE_PATH").filter(|path| Some(*path) != source_root.as_deref())
                {
                    import.warn(format!(
                        "{command} SOURCE_PATH {path:?} was not translated; the native backend builds from the archive root"
                    ));
                }
                if let Some(start) = args.iter().position(|arg| arg == "OPTIONS") {
                    for option in args.iter().skip(start + 1).take_while(|arg| {
                        !matches!(
                            arg.as_str(),
                            "OPTIONS_DEBUG" | "OPTIONS_RELEASE" | "MAYBE_UNUSED_VARIABLES"
                        )
                    }) {
                        match option.strip_prefix("-D").and_then(|s| s.split_once('=')) {
                            Some((key, val)) if !key.is_empty() && !option.contains('$') => {
                                options.insert(format!("{kind}.{key}"), string(val));
                            }
                            _ => {
                                import.warn(format!("review unsupported {kind} option {option:?}"))
                            }
                        }
                    }
                }
                if args
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "OPTIONS_DEBUG" | "OPTIONS_RELEASE"))
                {
                    import.warn(format!("review profile-specific options in {command}"));
                }
            }
            // Upstream config stays discoverable only where `find_package` already searches.
            "vcpkg_cmake_config_fixup"
                if import.upstream
                    && conditions == 0
                    && args
                        .iter()
                        .position(|arg| arg == "CONFIG_PATH")
                        .is_none_or(|at| {
                            let package = args
                                .iter()
                                .position(|arg| arg == "PACKAGE_NAME")
                                .and_then(|at| args.get(at + 1))
                                .map_or(old_name, |name| name.as_str());
                            let expand = |text: &str| text.replace("${PORT}", old_name);
                            args.get(at + 1)
                                .is_some_and(|path| searched(&expand(path), &expand(package)))
                        }) => {}
            "vcpkg_install_copyright" if conditions == 0 => {
                let key = "boba.vcpkg-copyright";
                match source_root.as_deref().and_then(|root| copyright(args, root)) {
                    Some((files, comment)) if !options.contains_key(key) => {
                        options.insert(
                            key.into(),
                            string(serde_json::to_string(&(old_name, files, comment))?),
                        );
                    }
                    _ => import.warn("unsupported vcpkg_install_copyright; expected one static FILE_LIST under the archive source root and an optional literal COMMENT"),
                }
            }
            // Layout-only steps the native backend's install already covers.
            "vcpkg_cmake_install"
            | "vcpkg_install_meson"
            | "vcpkg_fixup_pkgconfig"
            | "vcpkg_copy_pdbs"
                if import.upstream && conditions == 0 => {}
            "file"
                if import.upstream
                    && conditions == 0
                    && args.first().is_some_and(|op| op == "REMOVE_RECURSE")
                    && args[1..]
                        .iter()
                        .all(|path| path.starts_with("${CURRENT_PACKAGES_DIR}/debug/")) => {}
            _ => import.warn(format!("review untranslated portfile command {command}")),
        }
    }
    let release = upstream.or(distfile).ok_or_else(|| {
        Error::UnsupportedRecipe("no literal vcpkg source URL with SHA-512".into())
    })?;
    Ok(Port {
        name,
        versions: vec![release],
        deps: meta.dependencies(import),
        backend,
        options,
    })
}

fn copyright<'a>(args: &'a [String], root: &str) -> Option<(Vec<&'a str>, Option<&'a str>)> {
    let mut args = args.iter().map(String::as_str).peekable();
    let prefix = format!("{root}/");
    let (mut files, mut comment) = (Vec::new(), None);
    while let Some(arg) = args.next() {
        match arg {
            "COMMENT" if comment.is_none() => {
                let text = args.next()?;
                if text.contains('$') || matches!(text, "COMMENT" | "FILE_LIST") {
                    return None;
                }
                comment = Some(text);
            }
            "FILE_LIST" if files.is_empty() => {
                while let Some(path) = args.next_if(|arg| !matches!(*arg, "COMMENT" | "FILE_LIST"))
                {
                    let path = path.strip_prefix(&prefix)?;
                    if path == "."
                        || path.contains(['*', '?', '[', ']', '$', ';'])
                        || boba_core::SourceId::path(path).is_err()
                    {
                        return None;
                    }
                    files.push(path);
                }
                if files.is_empty() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    (!files.is_empty()).then_some((files, comment))
}

fn cmake_args(raw: &str, split_options: bool) -> Vec<String> {
    let mut sentinel = "\u{1f}".to_owned();
    while raw.contains(&sentinel) {
        sentinel.push('\u{1f}');
    }
    let mut quoted = false;
    let mut masked = String::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(next) = chars.next() {
                    if next == ';' {
                        masked.push(';');
                    } else {
                        masked.extend(['\\', next]);
                    }
                } else {
                    masked.push(ch);
                }
            }
            '"' => {
                quoted = !quoted;
                masked.push(ch);
            }
            ';' if split_options && !quoted => masked.push_str(&sentinel),
            _ => masked.push(ch),
        }
    }
    let mut in_options = false;
    let mut args = Vec::new();
    for arg in shlex::split(&masked).unwrap_or_default() {
        match arg.as_str() {
            "OPTIONS" => in_options = split_options,
            "OPTIONS_DEBUG" | "OPTIONS_RELEASE" | "MAYBE_UNUSED_VARIABLES" => in_options = false,
            _ if in_options => {
                args.extend(arg.split(&sentinel).map(str::to_owned));
                continue;
            }
            _ => {}
        }
        args.push(arg.replace(&sentinel, ";"));
    }
    args
}

pub(crate) fn hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn archive_extension(path: &str) -> Option<&'static str> {
    ["zip", "tar.gz", "tgz"].into_iter().find(|ext| {
        path.strip_suffix(ext)
            .is_some_and(|stem| stem.ends_with('.'))
    })
}

fn bracket_length(text: &str) -> Option<usize> {
    let after_open = text.strip_prefix('[')?;
    let equals = after_open.bytes().take_while(|&byte| byte == b'=').count();
    let body = after_open[equals..].strip_prefix('[')?;
    let close = format!("]{}]", &after_open[..equals]);
    Some(
        body.find(&close)
            .map_or(text.len(), |offset| equals + 2 + offset + close.len()),
    )
}

fn without_cmake_comments(text: &str) -> String {
    let mut output = String::new();
    let mut chars = text.char_indices().peekable();
    let mut quoted = false;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '\\' => {
                output.push(ch);
                if let Some((_, next)) = chars.next() {
                    output.push(next);
                }
            }
            '"' => {
                quoted = !quoted;
                output.push(ch);
            }
            '#' if !quoted => {
                if let Some(length) = bracket_length(&text[index + 1..]) {
                    while chars.next_if(|&(i, _)| i < index + 1 + length).is_some() {}
                } else {
                    while chars.next_if(|&(_, ch)| ch != '\n').is_some() {}
                }
                output.push(' ');
            }
            '[' if !quoted => {
                let end = index + bracket_length(&text[index..]).unwrap_or(1);
                while chars.next_if(|&(i, _)| i < end).is_some() {}
                output.push_str(&text[index..end]);
            }
            _ => output.push(ch),
        }
    }
    output
}

fn commands(text: &str) -> Vec<(String, Vec<String>)> {
    let text = without_cmake_comments(&text.replace("\r\n", "\n"));
    let mut commands = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_ascii_alphabetic() || ch == '_' {
            while chars
                .next_if(|&(_, ch)| ch.is_ascii_alphanumeric() || ch == '_')
                .is_some()
            {}
            let end = chars.peek().map_or(text.len(), |&(i, _)| i);
            while chars.next_if(|&(_, ch)| ch.is_whitespace()).is_some() {}
            let Some((open, _)) = chars.next_if(|&(_, ch)| ch == '(') else {
                continue;
            };
            let mut depth = 1usize;
            let mut quoted = false;
            while let Some((i, ch)) = chars.next() {
                match ch {
                    '\\' => {
                        chars.next();
                    }
                    '"' => quoted = !quoted,
                    '(' if !quoted => depth += 1,
                    ')' if !quoted => {
                        depth -= 1;
                        if depth == 0 {
                            let raw = &text[open + 1..i];
                            let name = text[start..end].to_ascii_lowercase();
                            let args = cmake_args(
                                raw,
                                matches!(
                                    name.as_str(),
                                    "vcpkg_cmake_configure" | "vcpkg_configure_meson"
                                ),
                            );
                            commands.push((name, args));
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    commands
}

/// Whether `find_package(<package>)` searches `path` under a prefix on every platform:
/// `(lib|share)/cmake/<name>`, `(lib|share)/<name>` or `(lib|share)/<name>/cmake`, where
/// `<name>` starts with `<package>`, ignoring case.
fn searched(path: &str, package: &str) -> bool {
    let parts: Vec<_> = path
        .trim_matches('"')
        .trim_end_matches('/')
        .split('/')
        .collect();
    matches!(
        parts.as_slice(),
        ["lib" | "share", name] | ["lib" | "share", "cmake", name] | ["lib" | "share", name, "cmake" | "CMake"]
            if name.to_ascii_lowercase().starts_with(&package.trim_matches('"').to_ascii_lowercase())
    ) && !package.trim_matches('"').is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_paths_must_match_the_package_name() {
        assert!(searched("lib/cmake/demo", "demo"));
        assert!(searched("\"share/Demo-1.0/cmake\"", "demo"));
        assert!(!searched("lib/cmake/internal", "demo"));
        assert!(!searched("cmake", "demo"));
        assert!(!searched("lib/cmake/demo", ""));
    }

    #[test]
    fn splits_unescaped_semicolons_in_cmake_options() {
        let (port, _) = parse_vcpkg(
            r#"vcpkg_from_github(REPO test/demo REF v1 SHA512 @SHA@)
vcpkg_cmake_configure(OPTIONS -DA=ON;-DB=OFF -DC=left\;right "-DBACKENDS=cpu;gpu")"#,
        );
        let port = port.unwrap();
        assert_eq!(port.options["cmake.A"].as_str(), Some("ON"));
        assert_eq!(port.options["cmake.B"].as_str(), Some("OFF"));
        assert_eq!(port.options["cmake.C"].as_str(), Some("left;right"));
        assert_eq!(port.options["cmake.BACKENDS"].as_str(), Some("cpu;gpu"));
    }

    #[test]
    fn distfile_filename_identifies_an_extensionless_archive() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("vcpkg.json");
        let out = dir.path().join("out");
        fs::write(&input, r#"{"name":"demo","version":"1.0.0"}"#).unwrap();
        fs::write(input.with_file_name("portfile.cmake"), format!("vcpkg_download_distfile(ARCHIVE URLS https://example.com/download FILENAME foo.tar.gz SHA512 {})", "0".repeat(128))).unwrap();
        crate::run(Ecosystem::Vcpkg, &input, &out, None, None, false).unwrap();
        assert!(
            fs::read_to_string(out.join("index-draft.toml"))
                .unwrap()
                .contains("https://example.com/download")
        );
    }

    fn parse_vcpkg(text: &str) -> (Result<Port, Error>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("vcpkg.json");
        fs::write(&input, r#"{"name":"demo","version":"1.0.0"}"#).unwrap();
        fs::write(
            input.with_file_name("portfile.cmake"),
            text.replace("@SHA@", &"0".repeat(128)),
        )
        .unwrap();
        let mut import = Import {
            ecosystem: Ecosystem::Vcpkg,
            registry: "vcpkg".into(),
            mappings: BTreeMap::new(),
            upstream: false,
            warnings: Vec::new(),
        };
        let port = vcpkg_port(
            &mut import,
            &fs::read_to_string(&input).unwrap(),
            &fs::read_to_string(input.with_file_name("portfile.cmake")).unwrap(),
        );
        (port, import.warnings)
    }

    #[test]
    fn reports_untranslated_source_subdirectory() {
        let root = "vcpkg_from_github(OUT_SOURCE_PATH SRC REPO test/project REF v1 SHA512 @SHA@)";
        let (_, warnings) = parse_vcpkg(&format!(
            "{root}\nvcpkg_cmake_configure(SOURCE_PATH \"${{SRC}}/cmake\")"
        ));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("SOURCE_PATH") && w.contains("/cmake"))
        );
        let (_, warnings) = parse_vcpkg(&format!(
            "{root}\nvcpkg_cmake_configure(SOURCE_PATH \"${{SRC}}\")"
        ));
        assert!(warnings.iter().all(|w| !w.contains("SOURCE_PATH")));
    }

    #[test]
    fn translates_static_vcpkg_copyright() {
        let root =
            "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO test/project REF v1 SHA512 @SHA@)";
        let (port, warnings) = parse_vcpkg(&format!(
            r#"{root}
vcpkg_install_copyright(COMMENT "License notes" FILE_LIST "${{SOURCE_PATH}}/LICENSE" "${{SOURCE_PATH}}/docs/Third Party.txt")"#
        ));
        assert!(warnings.is_empty(), "{warnings:?}");
        let port = port.unwrap();
        let option: serde_json::Value =
            serde_json::from_str(port.options["boba.vcpkg-copyright"].as_str().unwrap()).unwrap();
        assert_eq!(
            option,
            serde_json::json!(["demo", ["LICENSE", "docs/Third Party.txt"], "License notes"])
        );
    }

    #[test]
    fn warns_about_unsupported_vcpkg_copyright_arguments() {
        for args in [
            "FILE_LIST",
            "FILE_LIST ${SOURCE_PATH}/*.txt",
            "FILE_LIST ${SOURCE_PATH}/license[ab]",
            "FILE_LIST ${SOURCE_PATH}/$<CONFIG>",
            "FILE_LIST ${SOURCE_PATH}/../LICENSE",
            "FILE_LIST ${CURRENT_PORT_DIR}/LICENSE",
            "FILE_LIST ${SOURCE_PATH}/LICENSE COMMENT ${COPYRIGHT}",
        ] {
            let (port, warnings) = parse_vcpkg(&format!(
                "vcpkg_from_github(OUT_SOURCE_PATH SOURCE_PATH REPO test/project REF v1 SHA512 @SHA@)\nvcpkg_install_copyright({args})"
            ));
            assert!(!port.unwrap().options.contains_key("boba.vcpkg-copyright"));
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("unsupported vcpkg_install_copyright")),
                "{args}: {warnings:?}"
            );
        }
    }

    #[test]
    fn patch_downloads_are_not_used_as_sources() {
        for (extension, patch_arg) in [("diff", ""), ("zip", " PATCHES \"${FIX}\"")] {
            let (port, warnings) = parse_vcpkg(&format!(
                "vcpkg_download_distfile(FIX URLS https://example.com/fix.{extension} SHA512 @SHA@)\nvcpkg_download_distfile(ARCHIVE URLS https://example.com/source.zip SHA512 @SHA@{patch_arg})"
            ));
            assert!(port.unwrap().versions[0].url.ends_with("/source.zip"));
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("skipped patch download"))
            );
        }
    }

    #[test]
    fn conan_source_mirrors_use_first_url_and_report_alternatives() {
        let dir = tempfile::tempdir().unwrap();
        let recipe = dir.path().join("conanfile.py");
        let out = dir.path().join("out");
        fs::write(&recipe, "class Recipe(ConanFile):\n    name = 'demo'\n    def layout(self):\n        cmake_layout(self)\n").unwrap();
        let data = dir.path().join("conandata.yml");
        let write_urls = |urls| {
            fs::write(
                &data,
                format!(
                    "sources:\n  1.0.0:\n    url: {urls}\n    sha256: '{}'\n",
                    "0".repeat(64)
                ),
            )
            .unwrap();
        };
        write_urls("[https://example.com/source.zip, https://mirror.example.com/source.zip]");
        crate::run(Ecosystem::Conan, &recipe, &out, None, None, false).unwrap();
        let draft = fs::read_to_string(out.join("index-draft.toml")).unwrap();
        assert!(draft.contains("https://example.com/source.zip"));
        assert!(!draft.contains("mirror.example.com"));
        assert!(
            fs::read_to_string(out.join("MIGRATION.md"))
                .unwrap()
                .contains("https://mirror.example.com/source.zip")
        );
        write_urls("[]");
        let error = crate::run(Ecosystem::Conan, &recipe, &out, None, None, false).unwrap_err();
        assert!(error.to_string().contains("empty Conan source URL list"));
    }

    #[test]
    fn license_distfile_does_not_hide_source_archive() {
        let (port, warnings) = parse_vcpkg(
            "vcpkg_download_distfile(LICENSE URLS https://example.com/LICENSE SHA512 @SHA@)\nvcpkg_download_distfile(SOURCE URLS https://example.com/source.zip SHA512 @SHA@)",
        );
        assert!(port.unwrap().versions[0].url.ends_with("/source.zip"));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("skipped") && w.contains("LICENSE"))
        );
    }

    #[test]
    fn mixed_conan_archives_import_the_supported_release() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("conanfile.py");
        fs::write(&input, "class Demo(ConanFile):\n    name = 'demo'\n").unwrap();
        fs::write(input.with_file_name("conandata.yml"), format!(
            "sources:\n  '1.0.0':\n    url: https://example.com/valid.zip\n    sha256: '{0}'\n  '2.0.0':\n    url: https://example.com/unsupported.tar.xz\n    sha256: '{0}'\n",
            "0".repeat(64)
        )).unwrap();
        let out = dir.path().join("out");
        crate::run(Ecosystem::Conan, &input, &out, None, None, false).unwrap();
        let index = fs::read_to_string(out.join("index-draft.toml")).unwrap();
        assert!(index.contains("valid.zip") && !index.contains("unsupported.tar.xz"));
        let recipe = fs::read_to_string(out.join("recipe.toml")).unwrap();
        assert!(recipe.contains("1.0.0"));
        assert!(
            fs::read_to_string(out.join("MIGRATION.md"))
                .unwrap()
                .contains("unsupported source archive format")
        );
    }

    #[test]
    fn unsupported_conan_archive_is_rejected_before_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let recipe = dir.path().join("conanfile.py");
        fs::write(&recipe, "class Recipe(ConanFile):\n    name = 'demo'\n    def layout(self):\n        cmake_layout(self)\n").unwrap();
        fs::write(
            dir.path().join("conandata.yml"),
            format!(
                "sources:\n  1.0.0:\n    url: https://example.com/source.tar.xz\n    sha256: '{}'\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        let error = crate::run(
            Ecosystem::Conan,
            &recipe,
            &dir.path().join("out"),
            None,
            None,
            false,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported source archive format")
        );
        assert_eq!(
            archive_extension(https("https://example.com/z.tgz?token=x").unwrap().path()),
            Some("tgz")
        );
    }

    #[test]
    fn cmake_comments_do_not_supply_commands_or_options() {
        assert_eq!(
            commands(
                "#[=[\nfake(hidden)\n]=]\n# fake(line)\nreal(\"#literal\"\n#[[ junk ) ]] -Dlive=ON # hidden\n)"
            ),
            vec![("real".into(), vec!["#literal".into(), "-Dlive=ON".into()])]
        );
    }

    #[test]
    fn parses_portfile_commands_with_either_line_ending() {
        let text = "vcpkg_from_github(\n    REPO madler/zlib\n)";
        let expected = vec![(
            "vcpkg_from_github".into(),
            vec!["REPO".into(), "madler/zlib".into()],
        )];
        assert_eq!(commands(text), expected);
        assert_eq!(commands(&text.replace('\n', "\r\n")), expected);
    }

    #[test]
    fn archive_pin_is_checked_before_returning_blake3() {
        let bytes = b"test archive";
        for (sha512, checksum) in [
            (
                false,
                format!("{:x}", <Sha256 as sha2::Digest>::digest(bytes)),
            ),
            (
                true,
                format!("{:x}", <Sha512 as sha2::Digest>::digest(bytes)),
            ),
        ] {
            let mut release = Release {
                version: "1.0.0".parse().unwrap(),
                url: String::new(),
                checksum,
                sha512,
                filename: None,
            };
            let mut archive = tempfile::tempfile().unwrap();
            assert_eq!(
                checked_copy(bytes.as_slice(), &mut archive, &release).unwrap(),
                Digest::of(bytes)
            );
            release.checksum.replace_range(..2, "xx");
            assert!(
                checked_copy(bytes.as_slice(), &mut archive, &release)
                    .unwrap_err()
                    .to_string()
                    .contains("mismatch")
            );
        }
        assert!(https("http://example.com/archive").is_err());
        assert!(https("https://name:pass@example.com/archive").is_err());
    }
}
