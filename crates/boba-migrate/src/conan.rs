use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    Error, Import,
    project::{Dependency, Project},
};

pub(crate) fn locate(path: &Path) -> Result<(PathBuf, bool), Error> {
    let path = if path.is_dir() {
        let txt = path.join("conanfile.txt");
        if txt.is_file() {
            txt
        } else {
            path.join("conanfile.py")
        }
    } else {
        path.to_owned()
    };
    match path.file_name().and_then(|name| name.to_str()) {
        Some("conanfile.txt") => Ok((path, false)),
        Some("conanfile.py") => {
            let recipe = path.with_file_name("conandata.yml").is_file();
            Ok((path, recipe))
        }
        _ => Err(Error::Invalid(
            "expected conanfile.txt, conanfile.py, or their directory".into(),
        )),
    }
}

pub(crate) fn project(import: &mut Import, path: &Path) -> Result<Project, Error> {
    let text = fs::read_to_string(path)?;
    let python = path.extension().is_some_and(|ext| ext == "py");
    let name = python
        .then(|| attribute(&text, "name"))
        .flatten()
        .unwrap_or("migrated-project")
        .parse()?;
    let version = match python.then(|| attribute(&text, "version")).flatten() {
        Some(raw) => crate::numeric_semver(raw)
            .ok_or_else(|| Error::Invalid(format!("invalid Conan project version {raw:?}")))?,
        None => semver::Version::new(0, 0, 0),
    };
    Ok(Project {
        name,
        version,
        deps: dependencies(import, &text, python),
    })
}

pub(crate) fn attribute<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut triple = None;
    let mut recipe = false;
    let mut body_indent = None;
    text.lines().find_map(|line| {
        let line = python_line(line, &mut triple)?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            recipe = recipe_class(trimmed);
            body_indent = None;
            return None;
        }
        if !recipe || *body_indent.get_or_insert(indent) != indent {
            return None;
        }
        literal(assignment(trimmed, key)?)
    })
}

fn recipe_class(line: &str) -> bool {
    line.strip_prefix("class ")
        .and_then(|line| line.split_once('('))
        .and_then(|(_, bases)| bases.split_once(')'))
        .is_some_and(|(bases, tail)| {
            tail.trim() == ":"
                && bases
                    .split(',')
                    .any(|base| matches!(base.trim().rsplit('.').next(), Some("ConanFile")))
        })
}

fn python_line<'a>(line: &'a str, triple: &mut Option<u8>) -> Option<&'a str> {
    let mut quote = None;
    let mut contains_triple = triple.is_some();
    let bytes = line.as_bytes();
    let mut i = 0;
    while let Some(&ch) = bytes.get(i) {
        if ch == b'\\' && (quote.is_some() || triple.is_some()) {
            i += 2;
            continue;
        }
        if let Some(end) = *triple {
            if bytes[i..].starts_with(&[end; 3]) {
                *triple = None;
                i += 3;
                continue;
            }
        } else if let Some(end) = quote {
            if ch == end {
                quote = None;
            }
        } else if ch == b'#' {
            return (!contains_triple).then_some(&line[..i]);
        } else if matches!(ch, b'"' | b'\'') {
            if bytes[i..].starts_with(&[ch; 3]) {
                *triple = Some(ch);
                contains_triple = true;
                i += 3;
                continue;
            }
            quote = Some(ch);
        }
        i += 1;
    }
    (!contains_triple).then_some(line)
}

pub(crate) fn backend(text: &str) -> Option<&'static str> {
    let mut triple = None;
    let mut meson = false;
    for line in text
        .lines()
        .filter_map(|line| python_line(line, &mut triple))
    {
        let mut quote = None;
        let mut chars = line.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if let Some(end) = quote {
                if ch == '\\' {
                    chars.next();
                } else if ch == end {
                    quote = None;
                }
            } else if matches!(ch, '\'' | '"') {
                quote = Some(ch);
            } else if ch.is_ascii_alphabetic() || ch == '_' {
                while chars
                    .next_if(|&(_, ch)| ch.is_ascii_alphanumeric() || ch == '_')
                    .is_some()
                {}
                let end = chars.peek().map_or(line.len(), |&(i, _)| i);
                if line[end..].trim_start().starts_with('(') {
                    match &line[index..end] {
                        "cmake_layout" | "CMake" => return Some("cmake"),
                        "meson_layout" | "Meson" => meson = true,
                        _ => {}
                    }
                }
            }
        }
    }
    meson.then_some("meson")
}

/// Describes the first statement in a `source`, `generate`, `build`, `configure`, `layout` or
/// `package` hook that the static translation cannot reproduce.
pub(crate) fn untranslated_hook(text: &str) -> Option<String> {
    let mut triple = None;
    let mut hook: Option<(&str, usize)> = None;
    let mut statement = String::new();
    let mut helper = false;
    let mut body = None;
    for line in text
        .lines()
        .filter_map(|line| python_line(line, &mut triple))
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if statement.is_empty() {
            let indent = line.len() - line.trim_start().len();
            if hook.is_some_and(|(_, def)| indent <= def) {
                hook = None;
            }
            if indent == 0 {
                // Skip only definite helpers, so a class header split across lines is still scanned.
                helper = trimmed.starts_with("def ")
                    || (trimmed.starts_with("class ")
                        && trimmed.ends_with(':')
                        && !recipe_class(trimmed));
                body = None;
                continue;
            }
            if hook.is_none() && (helper || *body.get_or_insert(indent) != indent) {
                continue;
            }
            if hook.is_none() {
                hook = method_name(trimmed)
                    .filter(|name| {
                        matches!(
                            *name,
                            "source" | "generate" | "build" | "configure" | "layout" | "package"
                        )
                    })
                    .map(|name| (name, indent));
                if let Some((name, _)) = hook {
                    let signature: String =
                        trimmed.chars().filter(|c| !c.is_whitespace()).collect();
                    if ![
                        format!("def{name}(self):"),
                        format!("def{name}(self)->None:"),
                    ]
                    .contains(&signature)
                    {
                        return Some(format!("{name}() has untranslated signature `{signature}`"));
                    }
                }
                continue;
            }
        }
        let Some((name, _)) = hook else { continue };
        // Whitespace-free, so `def source (self)` and `variables = {...}` match like their compact forms.
        statement.extend(trimmed.chars().filter(|c| !c.is_whitespace()));
        let depth = statement.chars().fold(0i32, |depth, c| match c {
            '(' | '[' | '{' => depth + 1,
            ')' | ']' | '}' => depth - 1,
            _ => depth,
        });
        if depth > 0 {
            continue;
        }
        if !translatable(name, &statement) {
            return Some(format!("{name}() uses untranslated `{statement}`"));
        }
        statement.clear();
    }
    None
}

fn method_name(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("def")?;
    let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    rest[end..]
        .trim_start()
        .starts_with('(')
        .then_some(&rest[..end])
}

fn translatable(hook: &str, statement: &str) -> bool {
    let ident = |name: &str| {
        name != "self"
            && !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let constructed = |value: &str, types: &[&str]| {
        value
            .strip_suffix("(self)")
            .is_some_and(|name| types.contains(&name))
    };
    let assigned = |types: &[&str]| {
        statement
            .split_once('=')
            .is_some_and(|(name, value)| ident(name) && constructed(value, types))
    };
    let called = |types: &[&str], methods: &[&str]| {
        statement
            .strip_suffix("()")
            .and_then(|call| call.rsplit_once('.'))
            .is_some_and(|(object, method)| {
                methods.contains(&method) && (ident(object) || constructed(object, types))
            })
    };
    let removed = |prefix: &str| {
        statement
            .strip_prefix(prefix)
            .and_then(|arg| arg.strip_suffix(')'))
            .is_some_and(|arg| literal(arg).is_some())
    };
    statement == "pass"
        || match hook {
            "generate" => {
                let types = [
                    "CMakeToolchain",
                    "CMakeDeps",
                    "MesonToolchain",
                    "PkgConfigDeps",
                ];
                assigned(&types) || called(&types, &["generate"])
            }
            "build" => {
                assigned(&["CMake", "Meson"])
                    || called(&["CMake", "Meson"], &["configure", "build"])
            }
            "configure" => {
                statement == "ifself.options.shared:"
                    || removed("self.options.rm_safe(")
                    || removed("self.settings.rm_safe(")
            }
            "layout" => matches!(statement, "cmake_layout(self)" | "basic_layout(self)"),
            // Removals are skipped: Boba keeps the upstream install output the recipe prunes.
            "package" => {
                assigned(&["CMake", "Meson"])
                    || called(&["CMake", "Meson"], &["install"])
                    || (statement.starts_with("copy(self,")
                        && (statement.contains("\"licenses\"") || statement.contains("'licenses'")))
                    || ((statement.starts_with("rm(self,") || statement.starts_with("rmdir(self,"))
                        && statement.contains("self.package_folder"))
            }
            _ => false,
        }
}

fn assignment<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once('=')?;
    (name.trim() == key).then(|| value.trim())
}

fn literal(text: &str) -> Option<&str> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (value, rest) = text[1..].split_once(quote)?;
    (rest.trim().is_empty() && !value.contains('\\')).then_some(value)
}

pub(crate) fn dependencies(import: &mut Import, text: &str, python: bool) -> Vec<Dependency> {
    let mut deps = Vec::<Dependency>::new();
    let mut add = |import: &mut Import, line: usize, reference: &str| {
        let (versioned, revision) = reference
            .split_once('#')
            .map_or((reference, None), |(base, revision)| (base, Some(revision)));
        match versioned.split_once('/').and_then(|(name, value)| {
            Some(Dependency {
                name: import.mapped(name).ok()?,
                req: requirement(value)?,
                cfg: None,
                features: vec![],
                default_features: true,
            })
        }) {
            Some(dep) if !deps.iter().any(|given| given.name == dep.name) => {
                if let Some(revision) = revision {
                    import.warn(format!(
                        "line {line}: dropped Conan recipe revision {revision:?} from {versioned}"
                    ));
                }
                deps.push(dep);
            }
            _ => import.warn(format!(
                "line {line}: unsupported or repeated Conan reference {reference:?}"
            )),
        }
    };
    let mut section = "";
    let mut requirements_indent = None;
    let mut body_indent = None;
    let mut control_flow = false;
    let mut class_body = Some(0);
    let mut helper_class = false;
    let mut triple = None;
    let mut lines = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            if python {
                Some((index, python_line(line, &mut triple)?))
            } else {
                let comment = line.char_indices().find(|&(offset, ch)| {
                    ch == '#'
                        && (offset == 0
                            || line[..offset].ends_with(|ch: char| ch.is_whitespace() || ch == ']'))
                });
                Some((index, comment.map_or(line, |(offset, _)| &line[..offset])))
            }
        })
        .peekable();
    while let Some((index, raw)) = lines.next() {
        let line = raw.trim();
        let number = index + 1;
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !python {
            if let Some(heading) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = heading;
            } else {
                match section {
                    "requires" => add(import, number, line),
                    "tool_requires" | "build_requires" => {
                        import.warn(format!("line {number}: skipped tool dependency {line}"))
                    }
                    "options" => import.warn(format!(
                        "line {number}: translate Conan option {line:?} into native build options"
                    )),
                    _ => {}
                }
            }
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if indent == 0 {
            helper_class = line.starts_with("class ") && !recipe_class(line);
            class_body = if line.starts_with("class ") && line.ends_with(':') {
                None
            } else {
                Some(0)
            };
        } else if class_body.is_none() {
            class_body = Some(indent);
        }
        if requirements_indent.is_some_and(|depth| indent <= depth) {
            requirements_indent = None;
            body_indent = None;
        }
        if helper_class {
            continue;
        }
        if class_body == Some(indent)
            && line
                .strip_prefix("def requirements(self)")
                .and_then(|tail| tail.strip_suffix(':'))
                .is_some_and(|tail| {
                    let tail = tail.trim();
                    tail.is_empty()
                        || tail
                            .strip_prefix("->")
                            .is_some_and(|ty| !ty.trim().is_empty())
                })
        {
            requirements_indent = Some(indent);
            control_flow = false;
            continue;
        }
        if requirements_indent.is_some() && body_indent.is_none() {
            body_indent = Some(indent);
        }
        if requirements_indent.is_some()
            && matches!(
                line.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
                    .next(),
                Some(
                    "if" | "for"
                        | "while"
                        | "try"
                        | "with"
                        | "match"
                        | "return"
                        | "raise"
                        | "yield"
                        | "assert"
                        | "async"
                        | "break"
                        | "continue"
                )
            )
        {
            control_flow = true;
        }
        if let Some(value) = assignment(line, "default_options") {
            let mut value = value.to_owned();
            if value.starts_with('{') {
                while !value.ends_with('}') {
                    let Some((_, next)) = lines.next_if(|(_, next)| {
                        let next = next.trim();
                        next.is_empty() || next.starts_with(['"', '\'', '}'])
                    }) else {
                        break;
                    };
                    value.push_str(next.trim());
                }
            }
            let entries = if class_body == Some(indent) {
                value
                    .strip_prefix('{')
                    .and_then(|items| items.strip_suffix('}'))
                    .and_then(|items| {
                        let items = items.trim().trim_end_matches(',').trim();
                        if items.is_empty() {
                            return Some(Vec::new());
                        }
                        items
                            .split(',')
                            .map(|item| {
                                let (key, value) = item.trim().rsplit_once(':')?;
                                let value = value.trim();
                                if !matches!(value, "True" | "False" | "None")
                                    && literal(value).is_none()
                                    && value.parse::<i64>().is_err()
                                {
                                    return None;
                                }
                                Some((literal(key.trim())?, value))
                            })
                            .collect::<Option<Vec<_>>>()
                    })
            } else {
                None
            };
            if let Some(entries) = entries {
                for (option, value) in entries {
                    import.warn(format!("line {number}: translate Conan option {option}={value} into native build options"));
                }
            } else {
                import.warn(format!(
                    "line {number}: review dynamic Conan default_options assignment"
                ));
            }
        } else if let Some(value) = assignment(line, "requires") {
            if class_body != Some(indent) {
                import.warn(format!(
                    "line {number}: review conditional or nested Conan requires assignment"
                ));
                continue;
            }
            let mut value = value.to_owned();
            let delimited = value.starts_with('(') || value.starts_with('[');
            if delimited {
                while !(value.ends_with(')') || value.ends_with(']')) {
                    let Some((_, next)) = lines.next_if(|(_, next)| {
                        let line = next.trim();
                        line.is_empty() || line.starts_with(['"', '\'', ')', ']'])
                    }) else {
                        break;
                    };
                    value.push_str(next.trim());
                }
            }
            let sequence = value
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .or_else(|| value.strip_prefix('[').and_then(|s| s.strip_suffix(']')));
            let refs = match sequence {
                Some(items) if items.trim().is_empty() => Some(Vec::new()),
                items => items
                    .unwrap_or(&value)
                    .trim_end()
                    .trim_end_matches(',')
                    .split(',')
                    .map(|item| literal(item.trim()))
                    .collect::<Option<Vec<_>>>(),
            };
            if let Some(refs) = refs {
                for reference in refs {
                    add(import, number, reference);
                }
            } else {
                import.warn(format!(
                    "line {number}: review dynamic Conan requires assignment"
                ));
            }
        } else if line.contains("requires") || line.contains("requirements") {
            let reference = line
                .strip_prefix("self.requires(")
                .and_then(|s| s.strip_suffix(')'))
                .and_then(literal);
            if let (Some(reference), true) =
                (reference, body_indent == Some(indent) && !control_flow)
            {
                add(import, number, reference);
            } else {
                import.warn(format!(
                    "line {number}: review Conan requirements statement: {line}"
                ));
            }
        }
    }
    deps
}

fn requirement(value: &str) -> Option<semver::VersionReq> {
    if let Some(range) = value.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let parts = range
            .split_whitespace()
            .map(|part| {
                let number = part.trim_start_matches(['>', '<', '=', '~', '^']);
                let op = &part[..part.len() - number.len()];
                if op.is_empty() {
                    return None;
                }
                let version = crate::numeric_semver(number)?;
                if op == "~" && number.bytes().all(|byte| byte.is_ascii_digit()) {
                    Some(format!(
                        ">={version}, <{}.0.0",
                        version.major.checked_add(1)?
                    ))
                } else if op == "^" && version.major == 0 && version.minor == 0 {
                    match number {
                        "0" => Some(">=0.0.0, <1.0.0".into()),
                        "0.0" => Some(">=0.0.0, <0.1.0".into()),
                        _ => Some(format!("{op}{version}")),
                    }
                } else {
                    Some(format!("{op}{version}"))
                }
            })
            .collect::<Option<Vec<_>>>()?;
        parts.join(", ").parse().ok()
    } else {
        let version = crate::numeric_semver(value)?;
        format!("={version}").parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_accept_only_translatable_statements() {
        let recipe = r#"
class Recipe(ConanFile):
    def configure(self):
        if self.options.shared:
            self.options.rm_safe("fPIC")  # not needed
        self.settings.rm_safe("compiler.cppstd")

    def layout(self):
        cmake_layout(self)

    def generate(self):
        tc = CMakeToolchain(self)
        tc.generate()
        CMakeDeps(self).generate()

    def build(self):
        cmake = CMake(self)
        cmake.configure()
        cmake.build()

    def package(self):
        cmake = CMake(self)
        cmake.install()
"#;
        assert_eq!(untranslated_hook(recipe), None);
        for (hook, expected) in [
            (
                "def source (self):\n        get(self)",
                "source() uses untranslated `get(self)`",
            ),
            (
                "def generate(self):\n        tc.preprocessor_definitions['X'] = 1",
                "generate() uses untranslated `tc.preprocessor_definitions['X']=1`",
            ),
            (
                "def build(self):\n        CMake(self).configure(\n            variables = {'X': 1})",
                "build() uses untranslated `CMake(self).configure(variables={'X':1})`",
            ),
            (
                "def build(self): CMake(self).configure(variables={'X': 1})",
                "build() has untranslated signature `defbuild(self):CMake(self).configure(variables={'X':1})`",
            ),
            (
                "def build(\n            self):\n        pass",
                "build() has untranslated signature `defbuild(`",
            ),
            (
                "def package(self):\n        save(self, 'include/gen.h', '')",
                "package() uses untranslated `save(self,'include/gen.h','')`",
            ),
            (
                "def build(self):\n        def helper():\n            pass",
                "build() uses untranslated `defhelper():`",
            ),
        ] {
            assert_eq!(
                untranslated_hook(&format!("class Recipe(ConanFile):\n    {hook}\n")).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn reads_annotated_requirements_method() {
        let (deps, warnings) = parse(
            "class Recipe(ConanFile):\n    def requirements(self) -> None:\n        self.requires('fmt/1.0')",
        );
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name.to_string(), "fmtlib/fmt");
        assert!(warnings.is_empty());
    }

    #[test]
    fn requires_allows_a_spaced_trailing_comma() {
        assert_eq!(parse("requires = ('fmt/1.0', )").0.len(), 1);
        assert_eq!(parse("requires = ['zlib/1.0', ]").0.len(), 1);
    }

    #[test]
    fn txt_keeps_revision_pinned_version_and_reports_revision() {
        let mut import = Import {
            ecosystem: crate::Ecosystem::Conan,
            registry: "conan".into(),
            mappings: Default::default(),
            upstream: false,
            warnings: Vec::new(),
        };
        let deps = dependencies(&mut import, "[requires]\nfmt/1.2#rev # pin", false);
        assert_eq!(deps[0].req.to_string(), "=1.2.0");
        assert!(
            import
                .warnings
                .iter()
                .any(|w| w.contains("dropped") && w.contains("rev"))
        );
    }

    #[test]
    fn requires_after_control_flow_is_reported_not_imported() {
        for flow in [
            "if flag:\n            return",
            "return",
            "raise RuntimeError()",
            "for item in items:\n            pass",
        ] {
            let (deps, warnings) = parse(&format!(
                "class Recipe(ConanFile):\n    def requirements(self):\n        self.requires('fmt/1.0')\n        {flow}\n        self.requires('fake/1.0')"
            ));
            assert_eq!(deps.len(), 1);
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("review") && w.contains("fake/1.0"))
            );
        }
    }

    #[test]
    fn short_carets_use_the_last_specified_zero_component() {
        assert_eq!(requirement("[^0]").unwrap().to_string(), ">=0.0.0, <1.0.0");
        assert_eq!(
            requirement("[^0.0]").unwrap().to_string(),
            ">=0.0.0, <0.1.0"
        );
        assert!(
            requirement("[^0.2]")
                .unwrap()
                .matches(&"0.2.9".parse().unwrap())
        );
        assert!(
            !requirement("[^0.0.0]")
                .unwrap()
                .matches(&"0.0.1".parse().unwrap())
        );
    }

    #[test]
    fn txt_accepts_inline_comments() {
        let mut import = Import {
            ecosystem: crate::Ecosystem::Conan,
            registry: "conan".into(),
            mappings: Default::default(),
            upstream: false,
            warnings: Vec::new(),
        };
        let text = "[requires] # main\nfmt/1.0 # pinned\n[options] # settings\nfmt/*:header_only=True # note";
        assert_eq!(dependencies(&mut import, text, false).len(), 1);
        assert_eq!(import.warnings.len(), 1);
        assert!(!import.warnings[0].contains("# note"));
    }

    #[test]
    fn one_component_tilde_allows_new_minor_versions() {
        let req = requirement("[~1]").unwrap();
        assert!(req.matches(&"1.5.0".parse().unwrap()));
        assert!(!req.matches(&"2.0.0".parse().unwrap()));
        assert!(
            !requirement("[~1.2]")
                .unwrap()
                .matches(&"1.5.0".parse().unwrap())
        );
    }

    #[test]
    fn helper_methods_are_not_hooks() {
        let text = "def package(self):\n    save(self, 'x', '')\nclass Helper:\n    def package(self):\n        save(self, 'x', '')\nclass Recipe(ConanFile):\n    name = 'demo'\n";
        assert_eq!(untranslated_hook(text), None);
        assert!(untranslated_hook(&text.replace("class Helper:", "class R(ConanFile):")).is_some());
        let split = "class Recipe(\n    ConanFile,\n):\n    def build(self):\n        CMake(self).configure(variables={'X': 1})\n";
        assert!(untranslated_hook(split).is_some());
    }

    #[test]
    fn helper_class_requires_are_not_imported() {
        let (deps, _) = parse(
            "class Helper:\n    requires = 'fake/1.0'\n    def requirements(self):\n        self.requires('other/1.0')\nclass Recipe(ConanFile):\n    requires = 'fmt/11.1.4'\n",
        );
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name.to_string(), "fmtlib/fmt");
    }

    #[test]
    fn ignores_backend_names_in_comments_and_strings() {
        let text = "class R(ConanFile):\n    '''CMake(fake)'''\n    doc = 'cmake_layout(fake)'\n    # CMake(fake)\n";
        assert_eq!(backend(text), None);
        assert_eq!(backend(&format!("{text}    Meson (self)\n")), Some("meson"));
        assert_eq!(backend("cmake = CMake(self)"), Some("cmake"));
    }

    #[test]
    fn reads_only_direct_conan_recipe_attributes() {
        let text = "name = 'helper'\nclass Helper:\n    name = 'wrong'\nclass Recipe(ConanFile):\n    if flag:\n        name = 'nested'\n    name = 'real'";
        assert_eq!(attribute(text, "name"), Some("real"));
        assert_eq!(attribute("name = 'helper'", "name"), None);
    }

    #[test]
    fn accepts_unparenthesized_requires_tuples() {
        assert_eq!(
            parse("requires = \"fmt/11.1.4\", \"zlib/1.3.1\"").0.len(),
            2
        );
        assert_eq!(parse("requires = 'fmt/11.1.4',").0.len(), 1);
        assert_eq!(parse("requires = 'fmt/11.1.4', dynamic").0.len(), 0);
    }

    #[test]
    fn short_conan_range_bounds_compare_full_versions() {
        let req = requirement("[>1.2 <2]").unwrap();
        assert!(!req.matches(&"1.2.0".parse().unwrap()));
        assert!(req.matches(&"1.2.1".parse().unwrap()));
        assert!(!req.matches(&"2.0.0".parse().unwrap()));
    }

    fn parse(text: &str) -> (Vec<Dependency>, Vec<String>) {
        let mut import = Import {
            ecosystem: crate::Ecosystem::Conan,
            registry: "conan".into(),
            mappings: Default::default(),
            upstream: false,
            warnings: Vec::new(),
        };
        let deps = dependencies(&mut import, text, true);
        (deps, import.warnings)
    }

    #[test]
    fn requires_allows_comment_and_blank_lines() {
        let (deps, warnings) =
            parse("requires = (\n # comment\n\n 'fmt/1.0', # note\n 'zlib/1.0',\n)\n");
        assert_eq!(deps.len(), 2);
        assert!(warnings.is_empty());
    }

    #[test]
    fn triple_quoted_text_is_not_python_metadata() {
        let text = "class Recipe(ConanFile):\n    r\"\"\"docs\n    requires = 'fake/1.0'\n    name = 'fake'\n    \"\"\"\n    requires = 'fmt/1.0'\n    name = 'real'\n";
        let (deps, _) = parse(text);
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name.to_string(), "fmtlib/fmt");
        assert_eq!(attribute(text, "name"), Some("real"));
    }

    #[test]
    fn reports_static_and_dynamic_default_options() {
        let (_, warnings) = parse("default_options = {\n 'fmt/*:header_only': True,\n}\n");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("translate Conan option") && w.contains("header_only"))
        );
        let (_, warnings) = parse("default_options = choose_options()\n");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("review dynamic Conan default_options"))
        );
        let (_, warnings) = parse("default_options = {}\n");
        assert!(warnings.is_empty());
    }

    #[test]
    fn conditional_class_requires_is_reported_but_not_imported() {
        let mut import = Import {
            ecosystem: crate::Ecosystem::Conan,
            registry: "conan".into(),
            mappings: Default::default(),
            upstream: false,
            warnings: Vec::new(),
        };
        let text = "class Recipe(ConanFile):\n    name = 'demo'\n    if flag:\n        requires = 'bad/1.0'\n    requires = 'good/2.0'\n";
        let deps = dependencies(&mut import, text, true);
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].name.to_string(), "conan/good");
        assert!(
            import
                .warnings
                .iter()
                .any(|warning| warning.contains("line 4"))
        );
    }

    #[test]
    fn conan_literal_attributes_allow_inline_comments() {
        let text = "class Recipe(ConanFile):\n    name = 'foo#bar'# comment\n    version = \"1.2.3\"  # comment\n";
        assert_eq!(attribute(text, "name"), Some("foo#bar"));
        assert_eq!(attribute(text, "version"), Some("1.2.3"));
        assert_eq!(attribute("name = 'foo' + suffix # review", "name"), None);
    }
}
