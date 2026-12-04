use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use boba_core::Os;

use crate::{BuildBackend, BuildContext, Error, cmake::run};

pub struct MesonBackend;

impl BuildBackend for MesonBackend {
    fn name(&self) -> &'static str {
        "meson"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        let pkg_paths = ctx
            .dependency_prefixes
            .iter()
            .flat_map(|prefix| [prefix.join("lib/pkgconfig"), prefix.join("share/pkgconfig")])
            .chain(
                ctx.env
                    .vars
                    .get("PKG_CONFIG_PATH")
                    .into_iter()
                    .flat_map(|path| std::env::split_paths(path).collect::<Vec<PathBuf>>()),
            );
        let mut args = setup_args(ctx)?;
        let darwin = ctx.darwin_target();
        if let Some((arch, min_os)) = darwin {
            let file = ctx.build_dir.with_extension("darwin.ini");
            let sdk = ctx.darwin_sdk_path();
            let c = darwin_compiler(&ctx.toolchain.cc, arch, min_os, sdk)?;
            let cpp = darwin_compiler(
                ctx.toolchain.cxx.as_deref().unwrap_or(Path::new("c++")),
                arch,
                min_os,
                sdk,
            )?;
            fs::write(&file, format!("[binaries]\nc = {c}\ncpp = {cpp}\n"))?;
            args.extend(["--native-file".into(), file.into_os_string()]);
        }
        run(ctx, "meson", "configure", args, |command| {
            command.env("CC", &ctx.toolchain.cc).env(
                "PKG_CONFIG_PATH",
                std::env::join_paths(pkg_paths).map_err(io::Error::other)?,
            );
            if let Some(cxx) = &ctx.toolchain.cxx {
                command.env("CXX", cxx);
            }
            if let Some((_, min_os)) = darwin {
                command.env("MACOSX_DEPLOYMENT_TARGET", min_os.to_string());
            }
            let rpath = match ctx.toolchain.target.os {
                Os::Linux => Some("$ORIGIN/../lib"),
                Os::Macos => Some("@loader_path/../lib"),
                _ => None,
            };
            if let Some(rpath) = rpath {
                let ldflags = ctx.env.vars.get("LDFLAGS").map_or("", String::as_str);
                command.env("LDFLAGS", format!("{ldflags} '-Wl,-rpath,{rpath}'"));
            }
            Ok(())
        })
    }

    fn build(&self, ctx: &BuildContext) -> Result<(), Error> {
        run(
            ctx,
            "meson",
            "build",
            [
                "compile".into(),
                "-C".into(),
                ctx.build_dir.as_os_str().into(),
                "-j".into(),
                ctx.jobs.to_string().into(),
            ],
            |_| Ok(()),
        )
    }

    fn install(&self, ctx: &BuildContext) -> Result<(), Error> {
        run(
            ctx,
            "meson",
            "install",
            [
                "install".into(),
                "-C".into(),
                ctx.build_dir.as_os_str().into(),
                "--no-rebuild".into(),
            ],
            |command| {
                command.env_remove("DESTDIR");
                Ok(())
            },
        )?;
        if ctx.toolchain.target.os == Os::Macos {
            let canonical = ctx.install_dir.canonicalize()?.join("lib");
            repair_install_names(ctx, &ctx.install_dir, &canonical)?;
        }
        Ok(())
    }
}

fn repair_install_names(ctx: &BuildContext, dir: &Path, canonical: &Path) -> Result<(), Error> {
    let staged_lib = ctx.install_dir.join("lib");
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            repair_install_names(ctx, &path, canonical)?;
        } else if kind.is_file() {
            let mut magic = Vec::new();
            fs::File::open(&path)?.take(4).read_to_end(&mut magic)?;
            if !matches!(
                magic.as_slice(),
                b"\xfe\xed\xfa\xce"
                    | b"\xce\xfa\xed\xfe"
                    | b"\xfe\xed\xfa\xcf"
                    | b"\xcf\xfa\xed\xfe"
                    | b"\xca\xfe\xba\xbe"
                    | b"\xbe\xba\xfe\xca"
                    | b"\xca\xfe\xba\xbf"
                    | b"\xbf\xba\xfe\xca"
            ) {
                continue;
            }
            run(
                ctx,
                "otool",
                "meson-load-commands",
                ["-l".into(), path.clone().into_os_string()],
                |_| Ok(()),
            )?;
            let loads = fs::read_to_string(ctx.build_dir.join("boba-meson-load-commands.log"))?;
            let mut args = Vec::<OsString>::new();
            let mut changes = BTreeSet::new();
            let mut command = "";
            for line in loads.lines().map(str::trim_start) {
                if let Some(value) = line.strip_prefix("cmd ") {
                    command = value;
                }
                let Some((old, _)) = line
                    .strip_prefix("name ")
                    .and_then(|name| name.rsplit_once(" (offset "))
                else {
                    continue;
                };
                let old_path = Path::new(old);
                let Ok(relative) = old_path
                    .strip_prefix(canonical)
                    .or_else(|_| old_path.strip_prefix(&staged_lib))
                else {
                    continue;
                };
                let new = format!("@rpath/{}", relative.display());
                match command {
                    "LC_ID_DYLIB" if !args.iter().any(|arg| arg == "-id") => {
                        args.extend(["-id".into(), new.into()]);
                    }
                    "LC_LOAD_DYLIB"
                    | "LC_LOAD_WEAK_DYLIB"
                    | "LC_REEXPORT_DYLIB"
                    | "LC_LOAD_UPWARD_DYLIB"
                    | "LC_LAZY_LOAD_DYLIB"
                        if changes.insert(old) =>
                    {
                        args.extend(["-change".into(), old.into(), new.into()]);
                    }
                    _ => {}
                }
            }
            if !args.is_empty() {
                args.push(path.clone().into_os_string());
                run(
                    ctx,
                    "install_name_tool",
                    "meson-install-names",
                    args,
                    |_| Ok(()),
                )?;
                run(
                    ctx,
                    "codesign",
                    "meson-sign",
                    [
                        "--force".into(),
                        "--sign".into(),
                        "-".into(),
                        path.into_os_string(),
                    ],
                    |_| Ok(()),
                )?;
            }
        }
    }
    Ok(())
}

fn native_file_path(path: &Path) -> io::Result<String> {
    let value = path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "non-UTF-8 Meson native file path",
        )
    })?;
    Ok(escape_string(value))
}

fn escape_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn darwin_compiler(
    compiler: &Path,
    arch: &str,
    min_os: &boba_core::Version,
    sdk: Option<&Path>,
) -> io::Result<String> {
    let compiler = native_file_path(compiler)?;
    let sdk = match sdk {
        Some(path) => format!(", '-isysroot', '{}'", native_file_path(path)?),
        None => String::new(),
    };
    Ok(format!(
        "['{compiler}', '-arch', '{arch}', '-mmacosx-version-min={min_os}'{sdk}]"
    ))
}

fn checked_darwin_flags(
    option: &str,
    value: &str,
    arch: &str,
    min_os: &str,
    sdk: Option<&Path>,
) -> Result<String, Error> {
    let invalid = |reason| Error::ConfigureOption {
        option: option.into(),
        reason,
    };
    let flags = if value.starts_with('[') {
        format!("args = {value}")
            .parse::<toml::Table>()
            .ok()
            .and_then(|table| {
                table
                    .get("args")?
                    .as_array()?
                    .iter()
                    .map(|flag| flag.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
    } else {
        shlex::split(value)
    }
    .ok_or_else(|| invalid("expected a list of compiler arguments".into()))?;
    let mut remaining = flags.iter().map(String::as_str);
    while let Some(flag) = remaining.next() {
        let (name, joined) = flag
            .split_once('=')
            .map_or((flag, None), |(name, value)| (name, Some(value)));
        let (actual, selected) = match name {
            "-arch" => (joined.or_else(|| remaining.next()), Some(OsStr::new(arch))),
            "-mmacosx-version-min" | "-mmacos-version-min" => (joined, Some(OsStr::new(min_os))),
            "-isysroot" if flag == name => (remaining.next(), sdk.map(Path::as_os_str)),
            "--sysroot" => (
                joined.or_else(|| remaining.next()),
                sdk.map(Path::as_os_str),
            ),
            _ if flag.starts_with("-isysroot") => {
                (flag.strip_prefix("-isysroot"), sdk.map(Path::as_os_str))
            }
            _ => continue,
        };
        if let Some(selected) = selected {
            if actual.map(OsStr::new) != Some(selected) {
                return Err(invalid(format!(
                    "package argument {name} has value {actual:?}, but the toolchain selected {selected:?}"
                )));
            }
        }
    }
    let quoted = flags
        .iter()
        .map(|flag| format!("'{}'", escape_string(flag)))
        .collect::<Vec<_>>();
    Ok(format!("[{}]", quoted.join(", ")))
}

fn setup_args(ctx: &BuildContext) -> Result<Vec<OsString>, Error> {
    let library = if ctx.options.get("shared").is_some_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "on" | "true" | "yes" | "1" | "shared"
        )
    }) {
        "shared"
    } else {
        "static"
    };
    let mut args = vec![
        "setup".into(),
        ctx.build_dir.as_os_str().into(),
        ctx.source_dir.as_os_str().into(),
        if ctx.profile.eq_ignore_ascii_case("debug") {
            "--buildtype=debug"
        } else {
            "--buildtype=release"
        }
        .into(),
        "--prefix".into(),
        ctx.install_dir.as_os_str().into(),
        "--libdir=lib".into(),
        format!("-Ddefault_library={library}").into(),
    ];
    let darwin = ctx.darwin_target();
    for (option, value) in &ctx.options {
        let Some(key) = option.strip_prefix("meson.") else {
            continue;
        };
        let name = key.rsplit(':').next().unwrap_or(key);
        let name = name.strip_prefix("build.").unwrap_or(name);
        if let Some((arch, min_os)) = darwin {
            if matches!(
                name,
                "c_args"
                    | "cpp_args"
                    | "c_link_args"
                    | "cpp_link_args"
                    | "objc_args"
                    | "objcpp_args"
                    | "objc_link_args"
                    | "objcpp_link_args"
            ) {
                let flags = checked_darwin_flags(
                    option,
                    value,
                    arch,
                    &min_os.to_string(),
                    ctx.darwin_sdk_path(),
                )?;
                args.push(format!("-D{key}={flags}").into());
                continue;
            }
        }
        args.push(format!("-D{key}={value}").into());
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_conflicting_darwin_compile_and_link_flags() {
        let sdk = Some(Path::new("/SDKs/macOS Test.sdk"));
        for (option, flags, expected) in [
            ("meson.c_args", "-arch x86_64", "arm64"),
            (
                "meson.cpp_args",
                "['-mmacosx-version-min=11.0.0']",
                "12.3.0",
            ),
            (
                "meson.c_link_args",
                "-isysroot '/SDKs/Other Test.sdk'",
                "macOS Test.sdk",
            ),
            (
                "meson.cpp_link_args",
                "['-isysroot', '/SDKs/Other Test.sdk']",
                "macOS Test.sdk",
            ),
            (
                "meson.c_args",
                "'-isysroot=/SDKs/macOS Test.sdk'",
                "macOS Test.sdk",
            ),
        ] {
            assert!(matches!(
                checked_darwin_flags(option, flags, "arm64", "12.3.0", sdk),
                Err(Error::ConfigureOption { option: key, reason })
                    if key == option && reason.contains(expected)
            ));
        }
        let same = "['-arch', 'arm64', '-mmacosx-version-min=12.3.0', '-isysroot', '/SDKs/macOS Test.sdk', '-g']";
        assert_eq!(
            checked_darwin_flags("meson.cpp_args", same, "arm64", "12.3.0", sdk).unwrap(),
            same
        );
    }

    #[test]
    fn darwin_native_file_compiler_keeps_path_and_target_arguments_separate() {
        assert_eq!(
            darwin_compiler(
                Path::new("/sdk path/it's clang"),
                "x86_64",
                &boba_core::Version::new(13, 2, 0),
                None,
            )
            .unwrap(),
            "['/sdk path/it\\'s clang', '-arch', 'x86_64', '-mmacosx-version-min=13.2.0']"
        );
        assert_eq!(
            darwin_compiler(
                Path::new("clang++"),
                "arm64",
                &boba_core::Version::new(13, 2, 0),
                Some(Path::new("/SDKs/It's macOS.sdk")),
            )
            .unwrap(),
            "['clang++', '-arch', 'arm64', '-mmacosx-version-min=13.2.0', '-isysroot', '/SDKs/It\\'s macOS.sdk']"
        );
    }
}
