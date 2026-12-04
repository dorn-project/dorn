use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use boba_abi::CompilerFamily;
use boba_core::Os;
use boba_recipe::{Library, LibraryKind, Recipe, ResolvedRecipe, Step};

use crate::{BuildBackend, BuildContext, Error};

pub struct RecipeBackend;

impl BuildBackend for RecipeBackend {
    fn name(&self) -> &'static str {
        "recipe"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        fs::create_dir_all(&ctx.build_dir)?;
        Ok(())
    }

    fn build(&self, ctx: &BuildContext) -> Result<(), Error> {
        let recipe = load(ctx)?;
        if ctx.cross_arch()?.is_some() && !recipe.steps.is_empty() {
            return Err(Error::CrossRecipeSteps(ctx.package.clone()));
        }
        for step in &recipe.steps {
            run_step(ctx, step)?;
        }
        let driver = Driver {
            ctx,
            msvc: matches!(
                ctx.toolchain.compiler.family,
                CompilerFamily::Msvc | CompilerFamily::ClangCl
            ),
            commands: RefCell::new(Vec::new()),
        };
        let mut libs = BTreeMap::new();
        let mut visiting = BTreeSet::new();
        for lib in &recipe.libraries {
            build_library(&driver, &recipe, lib, &mut libs, &mut visiting)?;
        }
        for (i, exe) in recipe.executables.iter().enumerate() {
            label(&exe.name)?;
            let (objects, cxx) = driver.compile(
                i + recipe.libraries.len(),
                &exe.sources,
                &exe.include_dirs,
                &exe.defines,
                [None, None],
                &recipe,
            )?;
            let suffix = if ctx.toolchain.target.os == Os::Windows {
                ".exe"
            } else {
                ""
            };
            let output = driver.output("bin", &format!("{}{suffix}", exe.name))?;
            driver.link(
                &objects,
                cxx,
                &resolve_links(&recipe, &libs, &exe.link),
                &output,
                false,
                None,
            )?;
        }
        let file = fs::File::create(ctx.build_dir.join("compile_commands.json"))?;
        serde_json::to_writer(file, &driver.commands.into_inner()).map_err(io::Error::other)?;
        Ok(())
    }

    fn install(&self, ctx: &BuildContext) -> Result<(), Error> {
        let recipe = load(ctx)?;
        let outputs = ctx.build_dir.join("out");
        if outputs.is_dir() {
            let outputs = outputs.canonicalize()?;
            copy_tree(&outputs, &outputs, &ctx.install_dir)?;
        }
        let root = ctx.source_dir.canonicalize()?;
        for rule in recipe.install {
            boba_cache::validate_path(&rule.to).map_err(|e| invalid(e.to_string()))?;
            let input = root.join(rule.from);
            copy_tree(&root, &input, &ctx.install_dir.join(rule.to))?;
        }
        Ok(())
    }

    fn non_hermetic(&self, ctx: &BuildContext) -> Result<bool, Error> {
        Ok(!load(ctx)?.hermetic)
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Recipe(message.into())
}

fn load(ctx: &BuildContext) -> Result<ResolvedRecipe, Error> {
    let root = ctx.source_dir.canonicalize()?;
    let path = checked(&root, &root.join("recipe.toml"))?;
    let recipe = Recipe::from_str(&fs::read_to_string(path)?)
        .map_err(|e| invalid(e.to_string()))?
        .for_target(&ctx.toolchain.target);
    if recipe.package.name != ctx.package.name || recipe.package.version != ctx.package.version {
        return Err(invalid("recipe identity does not match the locked package"));
    }
    if recipe.source.strip_components != 0 || !recipe.source.patches.is_empty() {
        return Err(invalid(
            "embedded recipes require pre-applied patches and strip-components = 0",
        ));
    }
    Ok(recipe)
}

fn checked(root: &Path, path: &Path) -> Result<PathBuf, Error> {
    let resolved = path.canonicalize()?;
    if !resolved.starts_with(root) {
        return Err(invalid(format!(
            "file outside recipe root: {}",
            path.display()
        )));
    }
    Ok(resolved)
}

fn label(name: &str) -> Result<(), Error> {
    if !name
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b))
        || boba_cache::validate_path(name).is_err()
    {
        return Err(invalid(format!("invalid target or library name: {name}")));
    }
    Ok(())
}

fn copy_tree(root: &Path, from: &Path, to: &Path) -> Result<(), Error> {
    checked(root, from)?;
    let metadata = fs::symlink_metadata(from)?;
    if metadata.is_dir() {
        fs::create_dir_all(to)?;
        let mut entries = fs::read_dir(from)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            copy_tree(root, &entry.path(), &to.join(entry.file_name()))?;
        }
    } else if metadata.is_file() {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut target = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        std::io::copy(&mut fs::File::open(from)?, &mut target)?;
        target.set_permissions(metadata.permissions())?;
    } else {
        return Err(invalid(format!(
            "installation source is not a regular file: {}",
            from.display()
        )));
    }
    Ok(())
}

fn expand(root: &Path, patterns: &[String]) -> Result<Vec<PathBuf>, Error> {
    let mut files = BTreeSet::new();
    for pattern in patterns {
        if !pattern.contains(['*', '?', '[']) {
            let path = checked(root, &root.join(pattern))?;
            if !path.is_file() {
                return Err(invalid(format!("not a source file: {pattern}")));
            }
            files.insert(path);
            continue;
        }
        let pattern = glob::Pattern::new(pattern).map_err(|e| invalid(e.to_string()))?;
        let options = glob::MatchOptions {
            require_literal_separator: true,
            ..glob::MatchOptions::new()
        };
        let mut matched = false;
        let mut directories = vec![(root.to_path_buf(), PathBuf::new())];
        while let Some((dir, relative)) = directories.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let relative = relative.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    directories.push((entry.path(), relative));
                } else if pattern.matches_path_with(&relative, options) {
                    let path = checked(root, &entry.path())?;
                    if path.is_file() {
                        files.insert(path);
                        matched = true;
                    }
                }
            }
        }
        if !matched {
            return Err(invalid(format!(
                "source pattern matched no files: {pattern}"
            )));
        }
    }
    if files.is_empty() {
        return Err(invalid("compiled target has no sources"));
    }
    Ok(files.into_iter().collect())
}

fn prefixed(flag: &str, value: impl AsRef<OsStr>) -> OsString {
    let mut arg = OsString::from(flag);
    arg.push(value);
    arg
}

fn process(
    ctx: &BuildContext,
    program: &Path,
    args: &[OsString],
    step: Option<&Step>,
) -> Result<(), Error> {
    let path = ctx.build_dir.join("boba-recipe.log");
    let mut log = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(log, "{program:?} {args:?}")?;
    let mut command = Command::new(program);
    command
        .current_dir(&ctx.source_dir)
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    for (key, value) in &ctx.env.vars {
        if step.is_none()
            || [
                "CC",
                "CXX",
                "AR",
                "LD",
                "INCLUDE",
                "LIB",
                "LIBPATH",
                "SDKROOT",
                "DEVELOPER_DIR",
                "MACOSX_DEPLOYMENT_TARGET",
                "SYSTEMROOT",
                "WINDIR",
                "TMP",
                "TEMP",
                "TMPDIR",
                "VCINSTALLDIR",
                "VCTOOLSINSTALLDIR",
                "WINDOWSSDKDIR",
                "WINDOWSSDKVERSION",
            ]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key))
        {
            command.env(key, value);
        }
    }
    command.env(
        "PATH",
        std::env::join_paths(&ctx.env.path_dirs).map_err(|e| invalid(e.to_string()))?,
    );
    if let Some(step) = step {
        command.envs(&step.env);
    }
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        result => {
            let bytes = fs::read(&path)?;
            let text = String::from_utf8_lossy(&bytes);
            let tail = text.lines().rev().take(8).collect::<Vec<_>>();
            let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
            Err(invalid(format!(
                "{program:?} failed ({result:?}); log: {}\n{tail}",
                path.display()
            )))
        }
    }
}

fn run_step(ctx: &BuildContext, step: &Step) -> Result<(), Error> {
    let program = Path::new(&step.program);
    let path = if program.is_relative() && program.components().count() > 1 {
        let root = ctx.source_dir.canonicalize()?;
        checked(&root, &root.join(program))?
    } else {
        ctx.env
            .find_program(program)
            .ok_or_else(|| invalid(format!("step program not found: {program:?}")))?
    };
    if cfg!(windows)
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
    {
        return Err(invalid("recipe steps cannot use Windows batch files"));
    }
    process(
        ctx,
        &path,
        &step.args.iter().map(OsString::from).collect::<Vec<_>>(),
        Some(step),
    )
}

struct Driver<'a> {
    commands: RefCell<Vec<serde_json::Value>>,
    ctx: &'a BuildContext,
    msvc: bool,
}

fn msvc_compile_args(
    object: &Path,
    debug: bool,
    cxx: bool,
    standard: Option<&str>,
    includes: &[PathBuf],
    defines: &BTreeMap<String, String>,
) -> Vec<OsString> {
    let mut args = vec![
        "/nologo".into(),
        "/c".into(),
        if cxx { "/TP" } else { "/TC" }.into(),
        if debug { "/Od" } else { "/O2" }.into(),
        if debug { "/MDd" } else { "/MD" }.into(),
        prefixed("/Fo", object),
    ];
    if debug {
        args.push("/Z7".into());
    }
    if let Some(standard) = standard {
        args.push(prefixed("/std:", standard));
    }
    args.extend(includes.iter().map(|path| prefixed("/I", path)));
    args.extend(
        defines
            .iter()
            .map(|(name, value)| prefixed("/D", format!("{name}={value}"))),
    );
    args
}

fn msvc_output_args(output: &Path, import_lib: Option<&Path>) -> Vec<OsString> {
    let mut args = vec!["/nologo".into(), prefixed("/OUT:", output)];
    if let Some(import_lib) = import_lib {
        args.extend(["/DLL".into(), prefixed("/IMPLIB:", import_lib)]);
    }
    args
}

impl Driver<'_> {
    fn compiler(&self, cxx: bool) -> Result<&Path, Error> {
        if cxx && !self.msvc {
            self.ctx
                .toolchain
                .cxx
                .as_deref()
                .ok_or_else(|| invalid("C++ compiler is not available"))
        } else {
            Ok(&self.ctx.toolchain.cc)
        }
    }

    fn output(&self, dir: &str, name: &str) -> Result<PathBuf, Error> {
        let out = self.ctx.build_dir.join("out").join(dir);
        fs::create_dir_all(&out)?;
        Ok(out.join(name))
    }

    fn compile(
        &self,
        id: usize,
        patterns: &[String],
        includes: &[String],
        defines: &BTreeMap<String, String>,
        standards: [Option<&str>; 2],
        recipe: &ResolvedRecipe,
    ) -> Result<(Vec<PathBuf>, bool), Error> {
        let root = self.ctx.source_dir.canonicalize()?;
        let tool_path = |path: PathBuf| -> Result<PathBuf, Error> {
            if cfg!(windows) && self.msvc {
                // cl.exe does not accept verbatim Windows source paths.
                let relative = path
                    .strip_prefix(&root)
                    .map_err(|e| invalid(e.to_string()))?;
                if relative.as_os_str().is_empty() {
                    return Ok(".".into());
                }
                return Ok(relative.into());
            }
            Ok(path)
        };
        let dir = self.ctx.build_dir.join("obj").join(id.to_string());
        fs::create_dir_all(&dir)?;
        let includes = includes
            .iter()
            .chain(
                recipe
                    .libraries
                    .iter()
                    .flat_map(|lib| &lib.public_include_dirs),
            )
            .map(|path| tool_path(checked(&root, &root.join(path))?))
            .chain(
                self.ctx
                    .dependency_prefixes
                    .iter()
                    .map(|prefix| Ok(prefix.join("include"))),
            )
            .collect::<Result<Vec<_>, _>>()?;
        let debug = self.ctx.profile.eq_ignore_ascii_case("debug");
        let mut objects = Vec::new();
        let mut any_cxx = false;
        for (i, source) in expand(&root, patterns)?.into_iter().enumerate() {
            let cxx = match source.extension().and_then(OsStr::to_str) {
                Some("c") => false,
                Some("C" | "cc" | "cpp" | "cxx" | "c++") => true,
                _ => return Err(invalid(format!("unsupported source: {}", source.display()))),
            };
            any_cxx |= cxx;
            let standard = standards[usize::from(cxx)];
            let object = dir.join(format!("{i}.{}", if self.msvc { "obj" } else { "o" }));
            let mut args = if self.msvc {
                msvc_compile_args(&object, debug, cxx, standard, &includes, defines)
            } else {
                let mut args = vec![
                    "-c".into(),
                    if debug { "-O0" } else { "-O2" }.into(),
                    "-o".into(),
                    object.as_os_str().into(),
                ];
                if debug {
                    args.push("-g".into());
                }
                if self.ctx.toolchain.target.os != Os::Windows {
                    args.push("-fPIC".into());
                }
                self.deployment(&mut args);
                if let Some(standard) = standard {
                    args.push(prefixed("-std=", standard));
                }
                args.extend(includes.iter().map(|path| prefixed("-I", path)));
                args.extend(
                    defines
                        .iter()
                        .map(|(name, value)| prefixed("-D", format!("{name}={value}"))),
                );
                args
            };
            args.push(tool_path(source.clone())?.into_os_string());
            let compiler = self.compiler(cxx)?;
            process(self.ctx, compiler, &args, None)?;
            let arguments = std::iter::once(compiler.as_os_str())
                .chain(args.iter().map(OsString::as_os_str))
                .map(|arg| {
                    arg.to_str()
                        .ok_or_else(|| invalid("compiler command contains a non-UTF-8 argument"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            self.commands.borrow_mut().push(serde_json::json!({
                "directory": self.ctx.source_dir.to_str().ok_or_else(|| invalid("source directory is not UTF-8"))?,
                "file": source.to_str().ok_or_else(|| invalid("source file is not UTF-8"))?,
                "output": object.to_str().ok_or_else(|| invalid("object path is not UTF-8"))?,
                "arguments": arguments,
            }));
            objects.push(object);
        }
        Ok((objects, any_cxx))
    }

    fn deployment(&self, args: &mut Vec<OsString>) {
        if let boba_abi::CRuntime::Darwin { min_os } = &self.ctx.abi.c_runtime {
            args.push(prefixed("-mmacosx-version-min=", min_os.to_string()));
        }
    }

    fn archive(&self, objects: &[PathBuf], output: &Path) -> Result<(), Error> {
        let tool = self
            .ctx
            .toolchain
            .archiver
            .clone()
            .or_else(|| {
                self.ctx
                    .env
                    .find_program(Path::new(if self.msvc { "lib" } else { "ar" }))
            })
            .ok_or_else(|| invalid("static library archiver was not found"))?;
        let mut args = if self.msvc {
            msvc_output_args(output, None)
        } else {
            vec!["rcs".into(), output.as_os_str().into()]
        };
        args.extend(objects.iter().map(|path| path.as_os_str().into()));
        process(self.ctx, &tool, &args, None)
    }

    fn link(
        &self,
        objects: &[PathBuf],
        cxx: bool,
        links: &[Link],
        output: &Path,
        shared: bool,
        import_lib: Option<&Path>,
    ) -> Result<(), Error> {
        let mut args: Vec<OsString> = objects.iter().map(|path| path.as_os_str().into()).collect();
        if self.msvc {
            args.extend(msvc_output_args(output, import_lib));
        } else {
            if shared {
                args.push(
                    if self.ctx.toolchain.target.os == Os::Macos {
                        "-dynamiclib"
                    } else {
                        "-shared"
                    }
                    .into(),
                );
            }
            self.deployment(&mut args);
            args.extend(["-o".into(), output.as_os_str().into()]);
        }
        for prefix in &self.ctx.dependency_prefixes {
            args.push(prefixed(
                if self.msvc { "/LIBPATH:" } else { "-L" },
                prefix.join("lib"),
            ));
        }
        for link in links {
            match link {
                Link::Local(path, _) => args.push(path.as_os_str().into()),
                Link::External(name) => {
                    label(name)?;
                    args.push(
                        if self.msvc && !name.to_ascii_lowercase().ends_with(".lib") {
                            format!("{name}.lib").into()
                        } else if self.msvc {
                            name.into()
                        } else {
                            prefixed("-l", name)
                        },
                    );
                }
            }
        }
        let cxx = cxx
            || links
                .iter()
                .any(|link| matches!(link, Link::Local(_, true)));
        let tool = if self.msvc {
            self.ctx
                .toolchain
                .linker
                .clone()
                .or_else(|| self.ctx.env.find_program(Path::new("link.exe")))
                .ok_or_else(|| invalid("linker was not found"))?
        } else {
            self.compiler(cxx)?.to_path_buf()
        };
        process(self.ctx, &tool, &args, None)
    }
}

enum Link {
    Local(PathBuf, bool),
    External(String),
}

fn resolve_links(
    recipe: &ResolvedRecipe,
    built: &BTreeMap<String, (PathBuf, bool)>,
    names: &[String],
) -> Vec<Link> {
    let mut links = Vec::new();
    for name in names {
        if let Some(lib) = recipe.libraries.iter().find(|lib| &lib.name == name) {
            if let Some((path, cxx)) = built.get(name) {
                links.push(Link::Local(path.clone(), *cxx));
            }
            if lib.kind != LibraryKind::Shared {
                links.extend(resolve_links(recipe, built, &lib.link));
            }
        } else {
            links.push(Link::External(name.clone()));
        }
    }
    links
}

fn build_library(
    driver: &Driver<'_>,
    recipe: &ResolvedRecipe,
    lib: &Library,
    built: &mut BTreeMap<String, (PathBuf, bool)>,
    visiting: &mut BTreeSet<String>,
) -> Result<(), Error> {
    if built.contains_key(&lib.name) {
        return Ok(());
    }
    label(&lib.name)?;
    if !visiting.insert(lib.name.clone()) {
        return Err(invalid(format!("cyclic library link: {}", lib.name)));
    }
    for name in &lib.link {
        if let Some(dep) = recipe.libraries.iter().find(|other| &other.name == name) {
            build_library(driver, recipe, dep, built, visiting)?;
        }
    }
    if lib.kind != LibraryKind::HeaderOnly {
        let index = recipe
            .libraries
            .iter()
            .position(|item| item.name == lib.name)
            .expect("library is from recipe");
        let (objects, cxx) = driver.compile(
            index,
            &lib.sources,
            &lib.include_dirs,
            &lib.defines,
            [lib.c_standard.as_deref(), lib.cxx_standard.as_deref()],
            recipe,
        )?;
        let (dir, filename) = match (lib.kind, driver.msvc, &driver.ctx.toolchain.target.os) {
            (LibraryKind::Static, true, _) => ("lib", format!("{}.lib", lib.name)),
            (LibraryKind::Static, false, _) => ("lib", format!("lib{}.a", lib.name)),
            (_, true, _) => ("bin", format!("{}.dll", lib.name)),
            (_, _, Os::Macos) => ("lib", format!("lib{}.dylib", lib.name)),
            (_, _, Os::Windows) => ("bin", format!("{}.dll", lib.name)),
            _ => ("lib", format!("lib{}.so", lib.name)),
        };
        let output = driver.output(dir, &filename)?;
        if lib.kind == LibraryKind::Static {
            driver.archive(&objects, &output)?;
            built.insert(lib.name.clone(), (output, cxx));
        } else {
            let import_lib = driver
                .msvc
                .then(|| driver.output("lib", &format!("{}.lib", lib.name)))
                .transpose()?;
            driver.link(
                &objects,
                cxx,
                &resolve_links(recipe, built, &lib.link),
                &output,
                true,
                import_lib.as_deref(),
            )?;
            built.insert(lib.name.clone(), (import_lib.unwrap_or(output), cxx));
        }
    }
    visiting.remove(&lib.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_msvc_compile_archive_and_link_args() {
        let object = Path::new("obj dir/0.obj");
        let includes = ["include dir".into()];
        let defines = [("API_EXPORT".into(), "1".into())].into();
        assert_eq!(
            msvc_compile_args(object, false, false, None, &includes, &defines),
            [
                "/nologo",
                "/c",
                "/TC",
                "/O2",
                "/MD",
                "/Foobj dir/0.obj",
                "/Iinclude dir",
                "/DAPI_EXPORT=1"
            ]
        );
        assert_eq!(
            msvc_compile_args(object, true, true, Some("c++20"), &[], &BTreeMap::new()),
            [
                "/nologo",
                "/c",
                "/TP",
                "/Od",
                "/MDd",
                "/Foobj dir/0.obj",
                "/Z7",
                "/std:c++20"
            ]
        );
        assert_eq!(
            msvc_output_args(Path::new("bin/app.exe"), None),
            ["/nologo", "/OUT:bin/app.exe"]
        );
        assert_eq!(
            msvc_output_args(Path::new("lib/static.lib"), None),
            ["/nologo", "/OUT:lib/static.lib"]
        );
        assert_eq!(
            msvc_output_args(
                Path::new("bin/shared.dll"),
                Some(Path::new("lib/shared.lib"))
            ),
            [
                "/nologo",
                "/OUT:bin/shared.dll",
                "/DLL",
                "/IMPLIB:lib/shared.lib"
            ]
        );
    }

    #[test]
    fn expands_sorted_sources_and_rejects_empty_matches() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/z.c"), "").unwrap();
        fs::write(root.join("src/a.c"), "").unwrap();
        fs::write(root.join("src/ignore.h"), "").unwrap();
        assert_eq!(
            expand(&root, &["src/**/*.c".into(), "src/a.c".into()]).unwrap(),
            [root.join("src/a.c"), root.join("src/z.c")]
        );
        assert!(expand(&root, &[]).is_err());
        assert!(expand(&root, &["src/*.cpp".into()]).is_err());
    }
}
