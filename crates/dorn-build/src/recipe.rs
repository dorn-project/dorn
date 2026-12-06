use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use dorn_abi::CompilerFamily;
use dorn_core::{Arch, Os};
use dorn_recipe::{Library, LibraryKind, Recipe, ResolvedRecipe, Step};

use crate::{BuildBackend, BuildContext, Error};

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(target_os = "macos", path = "recipe/macos_sandbox.rs")]
mod sandbox;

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
            let outputs = checked(&ctx.build_dir.canonicalize()?, &outputs)?;
            check_step_outputs(&outputs)?;
            copy_tree(&outputs, &outputs, &ctx.install_dir, &ctx.install_dir, true)?;
        }
        let root = ctx.source_dir.canonicalize()?;
        for rule in recipe.install {
            dorn_cache::validate_path(&rule.to).map_err(|e| invalid(e.to_string()))?;
            let input = root.join(rule.from);
            copy_tree(
                &root,
                &input,
                &ctx.install_dir,
                &ctx.install_dir.join(rule.to),
                false,
            )?;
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
    let text = match &ctx.recipe {
        Some(text) => text.clone(),
        None => {
            let root = ctx.source_dir.canonicalize()?;
            fs::read_to_string(checked(&root, &root.join("recipe.toml"))?)?
        }
    };
    let recipe = Recipe::from_str(&text)
        .map_err(|e| invalid(e.to_string()))?
        .for_target(&ctx.toolchain.target);
    if recipe.package.name != ctx.package.name || recipe.package.version != ctx.package.version {
        return Err(invalid("recipe identity does not match the locked package"));
    }
    // Staging already applied a registry recipe's strip count and patches.
    if ctx.recipe.is_none()
        && (recipe.source.strip_components != 0 || !recipe.source.patches.is_empty())
    {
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
        || dorn_cache::validate_path(name).is_err()
    {
        return Err(invalid(format!("invalid target or library name: {name}")));
    }
    Ok(())
}

fn create_output_dir(root: &Path, dir: &Path) -> Result<(), Error> {
    let relative = dir
        .strip_prefix(root)
        .map_err(|err| invalid(err.to_string()))?;
    let mut path = root.to_path_buf();
    for component in std::iter::once(None).chain(relative.iter().map(Some)) {
        if let Some(component) = component {
            path.push(component);
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(invalid(format!(
                            "installation directory is a reparse point: {path:?}"
                        )));
                    }
                }
            }
            Ok(_) => return Err(invalid(format!("not an installation directory: {path:?}"))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => fs::create_dir(&path)?,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn copy_tree(
    root: &Path,
    from: &Path,
    install: &Path,
    to: &Path,
    preserve_links: bool,
) -> Result<(), Error> {
    checked(root, from)?;
    let metadata = fs::symlink_metadata(from)?;
    if metadata.is_dir() {
        create_output_dir(install, to)?;
        let mut entries = fs::read_dir(from)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            copy_tree(
                root,
                &entry.path(),
                install,
                &to.join(entry.file_name()),
                preserve_links,
            )?;
        }
    } else if metadata.is_file() {
        if let Some(dir) = to.parent() {
            create_output_dir(install, dir)?;
        }
        let mut target = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        std::io::copy(&mut fs::File::open(from)?, &mut target)?;
        target.set_permissions(metadata.permissions())?;
    } else if preserve_links && metadata.is_symlink() {
        let dir = to
            .parent()
            .ok_or_else(|| invalid("missing installation directory"))?;
        create_output_dir(install, dir)?;
        let target = fs::read_link(from)?;
        crate::staging::make_symlink(&target, to, fs::metadata(from)?.is_dir())?;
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

fn compile_process(
    ctx: &BuildContext,
    program: &Path,
    args: &[OsString],
    log_lock: &Mutex<()>,
) -> Result<(), Error> {
    let mut vars = BTreeMap::new();
    for (key, value) in &ctx.env.vars {
        vars.insert(OsString::from(key), OsString::from(value));
    }
    vars.insert(
        "PATH".into(),
        std::env::join_paths(&ctx.env.path_dirs).map_err(|e| invalid(e.to_string()))?,
    );
    let mut command = direct_command(ctx, program, vars);
    let output = command.args(args).stdin(Stdio::null()).output();
    let path = ctx.build_dir.join("dorn-recipe.log");
    let _guard = log_lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut log = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(log, "{program:?} {args:?}")?;
    match output {
        Ok(output) => {
            log.write_all(&output.stdout)?;
            log.write_all(&output.stderr)?;
            if output.status.success() {
                return Ok(());
            }
            let combined = [output.stdout, output.stderr].concat();
            let text = String::from_utf8_lossy(&combined);
            let tail = text.lines().rev().take(8).collect::<Vec<_>>();
            let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
            Err(invalid(format!(
                "{program:?} failed ({:?}); log: {}\n{tail}",
                Ok::<_, io::Error>(output.status),
                path.display()
            )))
        }
        Err(err) => Err(invalid(format!(
            "{program:?} failed ({:?}); log: {}\n",
            Err::<std::process::ExitStatus, _>(err),
            path.display()
        ))),
    }
}

fn process(
    ctx: &BuildContext,
    program: &Path,
    args: &[OsString],
    step: Option<&Step>,
) -> Result<(), Error> {
    let mut vars = BTreeMap::new();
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
            vars.insert(OsString::from(key), OsString::from(value));
        }
    }
    vars.insert(
        "PATH".into(),
        std::env::join_paths(&ctx.env.path_dirs).map_err(|e| invalid(e.to_string()))?,
    );
    if let Some(step) = step {
        vars.extend(
            step.env
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        vars.insert("DORN_BUILD_DIR".into(), ctx.build_dir.as_os_str().into());
        vars.insert(
            "DORN_INSTALL_DIR".into(),
            ctx.install_dir.as_os_str().into(),
        );
    }
    let mut command = if step.is_some() {
        step_command(ctx, program, vars)?
    } else {
        direct_command(ctx, program, vars)
    };
    let path = ctx.build_dir.join("dorn-recipe.log");
    let mut log = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(&path)?;
    writeln!(log, "{program:?} {args:?}")?;
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log.try_clone()?));
    match command.status() {
        Ok(status) if status.success() => {
            if step.is_some() {
                for dir in [&ctx.build_dir, &ctx.install_dir] {
                    check_step_outputs(dir)?;
                }
            }
            Ok(())
        }
        result => {
            log.rewind()?;
            let mut bytes = Vec::new();
            log.read_to_end(&mut bytes)?;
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

fn check_step_outputs(dir: &Path) -> Result<(), Error> {
    dorn_cache::validate_outputs(dir).map_err(|error| {
        invalid(format!(
            "invalid recipe outputs in {}: {error}",
            dir.display()
        ))
    })
}

fn direct_command(
    ctx: &BuildContext,
    program: &Path,
    vars: BTreeMap<OsString, OsString>,
) -> Command {
    let mut command = Command::new(program);
    command.current_dir(&ctx.source_dir).env_clear().envs(vars);
    command
}

fn step_command(
    ctx: &BuildContext,
    program: &Path,
    vars: BTreeMap<OsString, OsString>,
) -> Result<Command, Error> {
    #[cfg(target_os = "linux")]
    if let Some(bwrap) = ctx.env.find_program(Path::new("bwrap")) {
        return sandbox::command(ctx, &bwrap, program, vars);
    }
    #[cfg(target_os = "macos")]
    if Path::new(sandbox::LAUNCHER).try_exists()? {
        return sandbox::command(ctx, program, vars);
    }
    if !ctx.allow_unsandboxed {
        return Err(Error::SandboxUnavailable);
    }
    eprintln!("warning: running unsandboxed recipe step {program:?}");
    Ok(direct_command(ctx, program, vars))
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
    clang: bool,
    includes: &[PathBuf],
    defines: &BTreeMap<String, String>,
) -> Result<Vec<OsString>, Error> {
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
    if cxx {
        args.push("/EHsc".into());
    }
    if let Some(standard) = standard {
        let mode = if cxx { "c++" } else { "c" };
        if clang {
            args.push(match (cxx, standard) {
                (false, "latest" | "clatest") => "/clang:-std=c2x".into(),
                (true, "latest" | "c++latest") => "/std:c++latest".into(),
                (true, "23preview" | "c++23preview") => "/clang:-std=c++23".into(),
                _ if standard.as_bytes().first().is_some_and(u8::is_ascii_digit) => {
                    format!("/clang:-std={mode}{standard}").into()
                }
                _ => format!("/clang:-std={standard}").into(),
            });
        } else {
            let version = standard.strip_prefix(mode).unwrap_or(standard);
            if !cxx && !matches!(version, "11" | "17" | "latest") {
                return Err(invalid(format!(
                    "MSVC does not support C standard {standard}"
                )));
            }
            if cxx && !matches!(version, "14" | "17" | "20" | "23preview" | "latest") {
                return Err(invalid(format!(
                    "MSVC does not support C++ standard {standard}"
                )));
            }
            args.push(format!("/std:{mode}{version}").into());
        }
    }
    args.extend(includes.iter().map(|path| prefixed("/I", path)));
    args.extend(
        defines
            .iter()
            .map(|(name, value)| prefixed("/D", format!("{name}={value}"))),
    );
    Ok(args)
}

fn msvc_output_args(
    arch: &Arch,
    output: &Path,
    import_lib: Option<&Path>,
) -> Result<Vec<OsString>, Error> {
    let machine = match arch {
        Arch::X86_64 => "/MACHINE:X64",
        Arch::Aarch64 => "/MACHINE:ARM64",
        Arch::Other(name) => return Err(invalid(format!("unsupported MSVC architecture: {name}"))),
    };
    let mut args = vec!["/nologo".into(), machine.into(), prefixed("/OUT:", output)];
    if let Some(import_lib) = import_lib {
        args.extend(["/DLL".into(), prefixed("/IMPLIB:", import_lib)]);
    }
    Ok(args)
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
        let mut tasks = Vec::new();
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
                msvc_compile_args(
                    &object,
                    debug,
                    cxx,
                    standard,
                    self.ctx.toolchain.compiler.family == CompilerFamily::ClangCl,
                    &includes,
                    defines,
                )?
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
                args.extend(darwin_args(
                    self.ctx.darwin_target(),
                    self.ctx.darwin_sdk_path(),
                ));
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
            let compiler = self.compiler(cxx)?.to_path_buf();
            tasks.push((source, object, compiler, args));
        }

        let workers = self.ctx.jobs.max(1).min(tasks.len());
        if workers <= 1 {
            for (_, _, compiler, args) in &tasks {
                process(self.ctx, compiler, args, None)?;
            }
        } else {
            let next = AtomicUsize::new(0);
            let failed = AtomicBool::new(false);
            let first_error: Mutex<Option<Error>> = Mutex::new(None);
            let log_lock = Mutex::new(());
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        while !failed.load(Ordering::Relaxed) {
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            let Some((_, _, compiler, args)) = tasks.get(idx) else {
                                break;
                            };
                            if let Err(err) = compile_process(self.ctx, compiler, args, &log_lock) {
                                failed.store(true, Ordering::Relaxed);
                                let mut slot =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if slot.is_none() {
                                    *slot = Some(err);
                                }
                                break;
                            }
                        }
                    });
                }
            });
            if let Some(err) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
                return Err(err);
            }
        }

        let mut objects = Vec::with_capacity(tasks.len());
        for (source, object, compiler, args) in tasks {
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
            msvc_output_args(&self.ctx.toolchain.target.arch, output, None)?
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
            args.extend(msvc_output_args(
                &self.ctx.toolchain.target.arch,
                output,
                import_lib,
            )?);
        } else {
            let os = &self.ctx.toolchain.target.os;
            let darwin = *os == Os::Macos;
            let elf = *os == Os::Linux;
            if shared {
                args.push(if darwin { "-dynamiclib" } else { "-shared" }.into());
                if darwin || elf {
                    let filename = output
                        .file_name()
                        .ok_or_else(|| invalid("missing library filename"))?;
                    if darwin {
                        args.extend([
                            "-Xlinker".into(),
                            "-install_name".into(),
                            "-Xlinker".into(),
                            prefixed("@rpath/", filename),
                        ]);
                    } else {
                        args.push(prefixed("-Wl,-soname,", filename));
                    }
                }
            }
            if darwin {
                args.push("-Wl,-rpath,@loader_path/../lib".into());
            } else if elf {
                args.push(
                    if shared {
                        "-Wl,--enable-new-dtags,-rpath,$ORIGIN"
                    } else {
                        "-Wl,--enable-new-dtags,-rpath,$ORIGIN/../lib"
                    }
                    .into(),
                );
            }
            args.extend(darwin_args(
                self.ctx.darwin_target(),
                self.ctx.darwin_sdk_path(),
            ));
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
        process(self.ctx, &tool, &args, None)?;
        if let Some(import_lib) = import_lib {
            if !import_lib.is_file() {
                return Err(invalid(format!(
                    "{} did not produce an import library; export the public symbols from the DLL",
                    output.display()
                )));
            }
            match fs::remove_file(import_lib.with_extension("exp")) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

fn darwin_args(
    target: Option<(&str, &dorn_core::Version)>,
    sdk: Option<&Path>,
) -> impl Iterator<Item = OsString> {
    target
        .into_iter()
        .flat_map(|(arch, min_os)| {
            [
                "-arch".into(),
                arch.into(),
                prefixed("-mmacosx-version-min=", min_os.to_string()),
            ]
        })
        .chain(
            sdk.into_iter()
                .flat_map(|path| ["-isysroot".into(), path.as_os_str().into()]),
        )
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
            .ok_or_else(|| invalid(format!("unknown library: {}", lib.name)))?;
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

    #[cfg(unix)]
    #[test]
    fn recipe_outputs_preserve_links_without_writing_through_destination_aliases() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let outputs = temp.path().canonicalize().unwrap().join("out");
        let install = temp.path().join("install");
        fs::create_dir_all(outputs.join("lib")).unwrap();
        fs::write(outputs.join("lib/version"), b"bytes").unwrap();
        symlink("version", outputs.join("lib/latest")).unwrap();
        check_step_outputs(&outputs).unwrap();
        copy_tree(&outputs, &outputs, &install, &install, true).unwrap();
        assert_eq!(
            fs::read_link(install.join("lib/latest")).unwrap(),
            Path::new("version")
        );
        assert_eq!(fs::read(install.join("lib/latest")).unwrap(), b"bytes");

        fs::remove_dir_all(install.join("lib")).unwrap();
        symlink(&outputs, install.join("lib")).unwrap();
        assert!(copy_tree(&outputs, &outputs, &install, &install, true).is_err());
        assert!(!outputs.join("version").exists());
    }

    #[test]
    fn registry_recipe_replaces_the_archive_recipe_after_staging() {
        let temp = tempfile::tempdir().unwrap();
        let mut ctx = crate::cmake::tests::context(temp.path());
        fs::create_dir_all(&ctx.source_dir).unwrap();
        let text = r#"recipe = 1
[package]
name = "test"
version = "1.0.0"
[source]
url = "https://recipe.invalid/source.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
strip-components = 1
patches = [{ path = "patches/0001.patch", checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262" }]
[[library]]
name = "t"
kind = "static"
sources = ["t.c"]
"#;
        fs::write(ctx.source_dir.join("recipe.toml"), text).unwrap();
        assert!(load(&ctx).is_err());
        fs::write(ctx.source_dir.join("recipe.toml"), "untrusted").unwrap();
        ctx.recipe = Some(text.into());
        assert_eq!(load(&ctx).unwrap().source.strip_components, 1);
    }

    #[test]
    fn builds_msvc_compile_archive_and_link_args() {
        let object = Path::new("obj dir/0.obj");
        let includes = ["include dir".into()];
        let defines = [("API_EXPORT".into(), "1".into())].into();
        assert_eq!(
            msvc_compile_args(object, false, false, None, false, &includes, &defines).unwrap(),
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
            msvc_compile_args(object, true, true, Some("20"), false, &[], &BTreeMap::new())
                .unwrap(),
            [
                "/nologo",
                "/c",
                "/TP",
                "/Od",
                "/MDd",
                "/Foobj dir/0.obj",
                "/Z7",
                "/EHsc",
                "/std:c++20"
            ]
        );
        assert_eq!(
            msvc_output_args(&Arch::X86_64, Path::new("bin/app.exe"), None).unwrap(),
            ["/nologo", "/MACHINE:X64", "/OUT:bin/app.exe"]
        );
        assert_eq!(
            msvc_output_args(&Arch::Aarch64, Path::new("lib/static.lib"), None).unwrap(),
            ["/nologo", "/MACHINE:ARM64", "/OUT:lib/static.lib"]
        );
        assert_eq!(
            msvc_output_args(
                &Arch::X86_64,
                Path::new("bin/shared.dll"),
                Some(Path::new("lib/shared.lib"))
            )
            .unwrap(),
            [
                "/nologo",
                "/MACHINE:X64",
                "/OUT:bin/shared.dll",
                "/DLL",
                "/IMPLIB:lib/shared.lib"
            ]
        );
        let args = |standard, clang| {
            msvc_compile_args(object, false, false, Some(standard), clang, &[], &defines)
        };
        assert!(args("c17", false).unwrap().contains(&"/std:c17".into()));
        for standard in ["latest", "clatest"] {
            assert!(
                args(standard, false)
                    .unwrap()
                    .contains(&"/std:clatest".into())
            );
        }
        assert!(args("99", false).is_err());
        assert!(
            args("99", true)
                .unwrap()
                .contains(&"/clang:-std=c99".into())
        );
    }

    #[test]
    fn clang_cl_maps_explicit_dialects_and_standard_shorthand() {
        for (cxx, standard, expected) in [
            (false, "11", "/clang:-std=c11"),
            (false, "c11", "/clang:-std=c11"),
            (false, "gnu11", "/clang:-std=gnu11"),
            (false, "latest", "/clang:-std=c2x"),
            (false, "clatest", "/clang:-std=c2x"),
            (true, "17", "/clang:-std=c++17"),
            (true, "c++17", "/clang:-std=c++17"),
            (true, "gnu++17", "/clang:-std=gnu++17"),
            (true, "latest", "/std:c++latest"),
            (true, "c++latest", "/std:c++latest"),
            (true, "23preview", "/clang:-std=c++23"),
            (true, "c++23preview", "/clang:-std=c++23"),
        ] {
            let args = msvc_compile_args(
                Path::new("0.obj"),
                false,
                cxx,
                Some(standard),
                true,
                &[],
                &BTreeMap::new(),
            )
            .unwrap();
            assert_eq!(args.last().unwrap(), expected);
        }
        for (cxx, standard) in [(false, "gnu11"), (true, "gnu++17")] {
            assert!(
                msvc_compile_args(
                    Path::new("0.obj"),
                    false,
                    cxx,
                    Some(standard),
                    false,
                    &[],
                    &BTreeMap::new(),
                )
                .is_err()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn msvc_installed_dll_consumer() {
        windows_dll_consumer(&dorn_toolchain::MsvcProbe);
    }

    #[cfg(windows)]
    #[test]
    fn clang_cl_installed_dll_consumer() {
        windows_dll_consumer(&dorn_toolchain::ClangClProbe);
    }

    #[cfg(windows)]
    fn windows_dll_consumer(probe: &dyn dorn_toolchain::ToolchainProbe) {
        let env = dorn_toolchain::ProbeEnv::from_process();
        let host = dorn_core::Target::host();
        let Some(toolchain) = probe
            .probe(&env)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.target == host)
        else {
            eprintln!(
                "skipping DLL consumer: {} unavailable for {host}",
                probe.name()
            );
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let mut ctx = crate::cmake::tests::context(temp.path());
        ctx.host = host;
        ctx.env = dorn_toolchain::msvc_build_env(env, &toolchain).unwrap();
        ctx.toolchain = toolchain;
        ctx.profile = "release".into();
        ctx.dependency_prefixes.clear();
        let setup = |dir: &Path, recipe: &str, files: &[(&str, &str)]| {
            fs::create_dir_all(dir).unwrap();
            fs::write(
                dir.join("recipe.toml"),
                format!(
                    r#"recipe = 1
[package]
name = "test"
version = "1.0.0"
[source]
url = "file:///fixture"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
{recipe}"#
                ),
            )
            .unwrap();
            for (name, contents) in files {
                fs::write(dir.join(name), contents).unwrap();
            }
        };
        setup(
            &ctx.source_dir,
            r#"
[[library]]
name = "helper"
kind = "static"
sources = ["helper.cpp"]
cxx-standard = "17"

[[library]]
name = "answer"
kind = "shared"
sources = ["answer.c"]
defines = { BUILD_ANSWER = "1" }
c-standard = "11"
link = ["helper", "kernel32.lib"]

[[install]]
from = "answer.h"
to = "include/answer.h"
"#,
            &[
                ("helper.cpp", "extern \"C\" int helper(void) { return 42; }"),
                (
                    "answer.h",
                    "#ifdef BUILD_ANSWER\n#define API __declspec(dllexport)\n#else\n#define API __declspec(dllimport)\n#endif\nAPI int answer(void);\n",
                ),
                (
                    "answer.c",
                    "#include <windows.h>\n#include \"answer.h\"\nint helper(void);\nAPI int answer(void) { return GetCurrentProcessId() ? helper() : 0; }",
                ),
            ],
        );
        RecipeBackend.configure(&ctx).unwrap();
        RecipeBackend.build(&ctx).unwrap();
        RecipeBackend.install(&ctx).unwrap();
        let prefix = ctx.install_dir.clone();
        for file in [
            "bin/answer.dll",
            "lib/answer.lib",
            "lib/helper.lib",
            "include/answer.h",
        ] {
            assert!(prefix.join(file).is_file(), "{file}");
        }
        assert!(!prefix.join("lib/answer.exp").exists());

        ctx.source_dir = temp.path().join("consumer sources");
        ctx.build_dir = temp.path().join("consumer build");
        ctx.install_dir = temp.path().join("consumer install");
        ctx.dependency_prefixes.push(prefix.clone());
        setup(
            &ctx.source_dir,
            r#"
[[executable]]
name = "consumer"
sources = ["main.c"]
link = ["answer"]
"#,
            &[(
                "main.c",
                "#include <answer.h>\nint main(void) { return answer() != 42; }",
            )],
        );
        RecipeBackend.configure(&ctx).unwrap();
        RecipeBackend.build(&ctx).unwrap();
        RecipeBackend.install(&ctx).unwrap();
        let path = std::env::join_paths(
            std::iter::once(prefix.join("bin")).chain(ctx.env.path_dirs.clone()),
        )
        .unwrap();
        assert!(
            Command::new(ctx.install_dir.join("bin/consumer.exe"))
                .env("PATH", path)
                .status()
                .unwrap()
                .success()
        );
        eprintln!("{} built, installed and ran the DLL consumer", probe.name());
    }

    #[test]
    fn darwin_driver_flags_include_architecture_and_minimum_os() {
        let version = dorn_core::Version::new(11, 0, 0);
        assert_eq!(
            darwin_args(Some(("arm64", &version)), None).collect::<Vec<_>>(),
            ["-arch", "arm64", "-mmacosx-version-min=11.0.0"]
        );
        assert_eq!(
            darwin_args(Some(("arm64", &version)), Some(Path::new("/SDK test.sdk")))
                .collect::<Vec<_>>(),
            [
                "-arch",
                "arm64",
                "-mmacosx-version-min=11.0.0",
                "-isysroot",
                "/SDK test.sdk"
            ]
        );
        assert_eq!(darwin_args(None, None).count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn elf_recipe_driver_flags_for_gcc_and_clang() {
        let noop = dorn_toolchain::ProbeEnv::from_process()
            .find_program(Path::new("true"))
            .unwrap();
        for (family, cc, cxx) in [
            (CompilerFamily::Gcc, "gcc", "g++"),
            (CompilerFamily::Clang, "clang", "clang++"),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let mut ctx = crate::cmake::tests::context(temp.path());
            ctx.toolchain.compiler.family = family;
            ctx.toolchain.cc = temp.path().join(cc);
            ctx.toolchain.cxx = Some(temp.path().join(cxx));
            for tool in [&ctx.toolchain.cc, ctx.toolchain.cxx.as_ref().unwrap()] {
                std::os::unix::fs::symlink(&noop, tool).unwrap();
            }
            fs::create_dir(&ctx.source_dir).unwrap();
            let recipe_text = r#"
recipe = 1
[package]
name = "test"
version = "1.0.0"
[source]
url = "https://recipe.invalid/source.tar.gz"
checksum = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
[[library]]
name = "mixed"
kind = "shared"
sources = ["mixed.c", "mixed.cpp"]
c-standard = "c11"
cxx-standard = "c++17"
[[executable]]
name = "consumer"
sources = ["main.c"]
link = ["mixed"]
"#;
            fs::write(ctx.source_dir.join("recipe.toml"), recipe_text).unwrap();
            for source in ["mixed.c", "mixed.cpp", "main.c"] {
                fs::write(ctx.source_dir.join(source), "").unwrap();
            }
            RecipeBackend.configure(&ctx).unwrap();
            RecipeBackend.build(&ctx).unwrap();
            let db: Vec<serde_json::Value> = serde_json::from_slice(
                &fs::read(ctx.build_dir.join("compile_commands.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(db.len(), 3);
            for (entry, (tool, standard)) in db.iter().zip([
                (&ctx.toolchain.cc, Some("-std=c11")),
                (ctx.toolchain.cxx.as_ref().unwrap(), Some("-std=c++17")),
                (&ctx.toolchain.cc, None),
            ]) {
                let args = entry["arguments"].as_array().unwrap();
                assert_eq!(args[0].as_str(), tool.to_str());
                assert!(args.iter().any(|arg| arg == "-fPIC"), "{args:?}");
                assert_eq!(
                    args.iter()
                        .filter_map(serde_json::Value::as_str)
                        .find(|arg| arg.starts_with("-std=")),
                    standard
                );
            }
            let log = fs::read_to_string(ctx.build_dir.join("dorn-recipe.log")).unwrap();
            let lines: Vec<_> = log.lines().collect();
            let cxx = format!("{:?}", ctx.toolchain.cxx.unwrap());
            assert_eq!(lines.len(), 5, "{log}");
            assert!(lines[2].starts_with(&cxx), "{log}");
            assert!(lines[2].contains(r#""-shared", "-Wl,-soname,libmixed.so", "-Wl,--enable-new-dtags,-rpath,$ORIGIN""#), "{log}");
            assert!(lines[4].starts_with(&cxx), "{log}");
            assert!(
                lines[4].contains(r#""-Wl,--enable-new-dtags,-rpath,$ORIGIN/../lib""#),
                "{log}"
            );
            assert!(!lines[4].contains("-soname"), "{log}");
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn step_without_sandbox_requires_opt_in() {
        let temp = tempfile::tempdir().unwrap();
        let mut ctx = crate::cmake::tests::context(temp.path());
        let program = Path::new("tool");
        assert!(matches!(
            step_command(&ctx, program, BTreeMap::new()),
            Err(Error::SandboxUnavailable)
        ));
        ctx.allow_unsandboxed = true;
        assert_eq!(
            step_command(&ctx, program, BTreeMap::new())
                .unwrap()
                .get_program(),
            program.as_os_str()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_recipe_sandbox_compiles_and_denies_host_access_without_fallback() {
        use std::net::{TcpListener, TcpStream};

        use dorn_toolchain::{AppleProbe, ToolchainProbe};

        let temp = tempfile::Builder::new()
            .prefix("dorn sandbox \"quoted\"\\")
            .tempdir_in("/tmp")
            .unwrap();
        let mut ctx = crate::cmake::tests::context(temp.path());
        ctx.env = dorn_toolchain::ProbeEnv::from_process();
        ctx.env
            .vars
            .insert("DORN_TEST_AMBIENT".into(), "not-declared".into());
        ctx.dependency_prefixes = vec![temp.path().join("dependency")];
        ctx.host = dorn_core::Target::host();
        ctx.env.vars.remove("CC");
        ctx.env.vars.remove("CXX");
        ctx.env.vars.remove("SDKROOT");
        ctx.toolchain = AppleProbe
            .probe(&ctx.env)
            .unwrap()
            .into_iter()
            .find(|toolchain| toolchain.target == ctx.host)
            .expect("native Apple toolchain with SDK");
        ctx.env.path_dirs = vec![ctx.source_dir.clone(), "/usr/bin".into(), "/bin".into()];
        for dir in [
            &ctx.source_dir,
            &ctx.build_dir,
            &ctx.install_dir,
            &ctx.dependency_prefixes[0],
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        let wrapper = ctx.source_dir.join("clang");
        std::os::unix::fs::symlink("/usr/bin/true", &wrapper).unwrap();
        fs::write(
            ctx.source_dir.join("main.c"),
            "#include <stdio.h>\nint main(void) { puts(\"sandboxed\"); }",
        )
        .unwrap();
        let private = temp.path().join("host-data");
        fs::write(&private, "outside").unwrap();
        let step = |program: &str, args: &[&str]| Step {
            program: program.into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            env: [("DECLARED".into(), "allowed".into())].into(),
            cfg: None,
        };
        run_step(
            &ctx,
            &step(
                "/bin/sh",
                &[
                    "-ec",
                    r#"
            test "$DECLARED" = allowed
            test -z "${DORN_TEST_AMBIENT+x}"
            test -z "${CC+x}${CXX+x}"
            if /bin/cat "$1" || /usr/bin/touch "$2" || /usr/bin/touch readonly; then exit 1; fi
            /usr/bin/cc main.c -o "$DORN_BUILD_DIR/hello"
            "$DORN_BUILD_DIR/hello" > "$DORN_INSTALL_DIR/result"
            /usr/bin/touch "$TMPDIR/temp-output"
        "#,
                    "recipe-step",
                    private.to_str().unwrap(),
                    ctx.dependency_prefixes[0]
                        .join("readonly")
                        .to_str()
                        .unwrap(),
                ],
            ),
        )
        .unwrap();
        assert!(!ctx.source_dir.join("readonly").exists());
        assert!(!ctx.dependency_prefixes[0].join("readonly").exists());
        assert!(ctx.build_dir.join("temp-output").is_file());
        assert_eq!(
            fs::read_to_string(ctx.install_dir.join("result")).unwrap(),
            "sandboxed\n"
        );

        let mut prefer_wrapper = step(
            "/bin/sh",
            &[
                "-ec",
                r#"test "$(command -v "$CC")" = "$1""#,
                "recipe-step",
                wrapper.to_str().unwrap(),
            ],
        );
        prefer_wrapper.env.insert("CC".into(), "clang".into());
        prefer_wrapper.env.insert(
            "PATH".into(),
            std::env::join_paths([ctx.source_dir.as_path(), Path::new("/usr/bin")])
                .unwrap()
                .into_string()
                .unwrap(),
        );
        run_step(&ctx, &prefer_wrapper).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let _client = TcpStream::connect(address).unwrap();
        assert!(
            run_step(
                &ctx,
                &step(
                    "/usr/bin/nc",
                    &["-vz", "-w", "1", "127.0.0.1", &address.port().to_string()],
                ),
            )
            .is_err()
        );
        let log = fs::read_to_string(ctx.build_dir.join("dorn-recipe.log")).unwrap();
        assert!(
            log.lines()
                .any(|line| line.starts_with("nc:") && line.contains("Operation not permitted")),
            "{log}"
        );

        let outside = temp.path().join("no-fallback");
        ctx.allow_unsandboxed = true;
        assert!(run_step(&ctx, &step("/usr/bin/touch", &[outside.to_str().unwrap()]),).is_err());
        assert!(!outside.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bubblewrap_step_blocks_host_tcp_and_protects_source() {
        use std::net::{TcpListener, TcpStream};

        let temp = tempfile::tempdir().unwrap();
        let mut ctx = crate::cmake::tests::context(temp.path());
        ctx.env = dorn_toolchain::ProbeEnv::from_process();
        ctx.env
            .vars
            .insert("DORN_TEST_AMBIENT".into(), "not-declared".into());
        ctx.dependency_prefixes.clear();
        ctx.toolchain.cc = "/usr/bin/cc".into();
        ctx.toolchain.cxx = None;
        for dir in [&ctx.source_dir, &ctx.build_dir, &ctx.install_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        let step = |program: &str, args: &[&str]| Step {
            program: program.into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            env: [("DECLARED".into(), "allowed".into())].into(),
            cfg: None,
        };
        if ctx.env.find_program(Path::new("bwrap")).is_none() {
            eprintln!("skipping bubblewrap test: bwrap missing");
            return;
        }
        run_step(
            &ctx,
            &step(
                "/bin/sh",
                &[
                    "-ec",
                    r#"
            test "$DECLARED" = allowed
            test -z "${DORN_TEST_AMBIENT+x}"
            if touch readonly; then exit 1; fi
            touch "$DORN_BUILD_DIR/build-output" "$DORN_INSTALL_DIR/install-output"
        "#,
                ],
            ),
        )
        .unwrap();
        assert!(!ctx.source_dir.join("readonly").exists());
        assert!(ctx.build_dir.join("build-output").is_file());
        assert!(ctx.install_dir.join("install-output").is_file());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let _client = TcpStream::connect(address).unwrap();
        assert!(
            run_step(
                &ctx,
                &step(
                    "curl",
                    &[
                        "--noproxy",
                        "*",
                        "--connect-timeout",
                        "1",
                        "--max-time",
                        "2",
                        &format!("http://{address}"),
                    ]
                )
            )
            .is_err()
        );
        let log = fs::read_to_string(ctx.build_dir.join("dorn-recipe.log")).unwrap();
        assert!(log.contains("Failed to connect"), "{log}");
        assert!(matches!(
            run_step(&ctx, &step("/bin/sh", &["-ec", "ln -s /usr/bin/true \"$DORN_BUILD_DIR/unsafe\""])),
            Err(Error::Recipe(message)) if message.contains("target must be a relative portable path")
        ));
        eprintln!("bubblewrap denied host TCP and source writes; writable outputs worked");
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
