use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use boba_core::{Os, Version};
use boba_toolchain::macos_version;

use crate::{BuildBackend, BuildContext, Error, cmake::run};

pub struct MesonBackend;

impl BuildBackend for MesonBackend {
    fn name(&self) -> &'static str {
        "meson"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        let cross = ctx.cross_arch()?;
        let linux_cross = cross.is_some() && ctx.toolchain.target.os == Os::Linux;
        let darwin_cross = cross.is_some() && ctx.toolchain.target.os == Os::Macos;
        let mut args = setup_args(ctx, darwin_cross)?;
        if let Some(arch) = cross.filter(|_| linux_cross) {
            fs::create_dir_all(&ctx.build_dir)?;
            let file = ctx.build_dir.join("boba-cross.ini");
            fs::write(&file, linux_cross_file(ctx, arch))?;
            args.extend(["--cross-file".into(), file.into_os_string()]);
        }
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
        let darwin = ctx.darwin_target();
        if let Some((arch, min_os)) = darwin {
            let file = ctx.build_dir.with_extension("darwin.ini");
            fs::write(&file, darwin_machine_file(ctx, arch, min_os, darwin_cross)?)?;
            args.extend([
                if darwin_cross {
                    "--cross-file"
                } else {
                    "--native-file"
                }
                .into(),
                file.into_os_string(),
            ]);
        }
        run(ctx, "meson", "configure", args, |command| {
            command.env("CC", &ctx.toolchain.cc).env(
                "PKG_CONFIG_PATH",
                std::env::join_paths(pkg_paths).map_err(io::Error::other)?,
            );
            if let Some(cxx) = &ctx.toolchain.cxx {
                command.env("CXX", cxx);
            }
            if linux_cross {
                command.env_remove("PKG_CONFIG_PATH");
            }
            if let Some((_, min_os)) = darwin {
                command.env("MACOSX_DEPLOYMENT_TARGET", min_os.to_string());
            }
            let rpath = match ctx.toolchain.target.os {
                Os::Linux => Some("$ORIGIN/../lib"),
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

fn linux_cross_file(ctx: &BuildContext, arch: &str) -> String {
    use std::fmt::Write;

    let quote = |path: &Path| {
        format!(
            "'{}'",
            path.to_string_lossy()
                .replace('\\', "\\\\")
                .replace('\'', "\\'")
        )
    };
    let pkg_config = ctx.env.find_program(Path::new("pkg-config"));
    let mut file = String::from("[binaries]\n");
    for (key, path) in [
        ("c", Some(&ctx.toolchain.cc)),
        ("cpp", ctx.toolchain.cxx.as_ref()),
        ("ar", ctx.toolchain.archiver.as_ref()),
        ("pkg-config", pkg_config.as_ref()),
    ] {
        if let Some(path) = path {
            writeln!(file, "{key} = {}", quote(path)).unwrap();
        }
    }
    let pkg_dirs = ctx
        .dependency_prefixes
        .iter()
        .flat_map(|p| [p.join("lib/pkgconfig"), p.join("share/pkgconfig")])
        .map(|path| quote(&path))
        .collect::<Vec<_>>()
        .join(", ");
    write!(file,
        "\n[properties]\nneeds_exe_wrapper = true\npkg_config_libdir = [{pkg_dirs}]\n\n[host_machine]\nsystem = 'linux'\ncpu_family = '{arch}'\ncpu = '{arch}'\nendian = 'little'\n"
    ).unwrap();
    file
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

const DARWIN_LANGUAGES: [(&str, &str); 4] = [
    ("c", "CFLAGS"),
    ("cpp", "CXXFLAGS"),
    ("objc", "OBJCFLAGS"),
    ("objcpp", "OBJCXXFLAGS"),
];

const DARWIN_RPATH: &str = "-Wl,-rpath,@loader_path/../lib";

fn darwin_flags(arch: &str, min_os: &Version, sdk: Option<&Path>) -> io::Result<Vec<String>> {
    let mut flags = vec![
        "-arch".into(),
        arch.into(),
        format!("-mmacosx-version-min={min_os}"),
    ];
    if let Some(path) = sdk {
        flags.extend([
            "-isysroot".into(),
            path.to_str()
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 Meson SDK path")
                })?
                .into(),
        ]);
    }
    Ok(flags)
}

fn env_flags(ctx: &BuildContext, name: &str) -> io::Result<Vec<String>> {
    let value = ctx.env.vars.get(name).map_or("", String::as_str);
    shlex::split(value).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid quoting in {name}"),
        )
    })
}

fn darwin_machine_file(
    ctx: &BuildContext,
    arch: &str,
    min_os: &Version,
    cross: bool,
) -> io::Result<String> {
    let c = native_file_path(&ctx.toolchain.cc)?;
    let cpp = native_file_path(ctx.toolchain.cxx.as_deref().unwrap_or(Path::new("c++")))?;
    let mut file =
        format!("[binaries]\nc = '{c}'\ncpp = '{cpp}'\nobjc = '{c}'\nobjcpp = '{cpp}'\n");
    if let Some(ar) = &ctx.toolchain.archiver {
        file.push_str(&format!("ar = '{}'\n", native_file_path(ar)?));
    }
    if cross {
        let cpu = if arch == "arm64" { "aarch64" } else { arch };
        if let Some(pkg_config) = ctx.env.find_program(Path::new("pkg-config")) {
            file.push_str(&format!(
                "pkg-config = '{}'\n",
                native_file_path(&pkg_config)?
            ));
        }
        file.push_str(&format!(
            "\n[host_machine]\nsystem = 'darwin'\ncpu_family = '{cpu}'\ncpu = '{cpu}'\nendian = 'little'\n\n[properties]\nneeds_exe_wrapper = true\n"
        ));
    }
    file.push_str("\n[built-in options]\n");
    let target = darwin_flags(arch, min_os, ctx.darwin_sdk_path())?;
    let cppflags = env_flags(ctx, "CPPFLAGS")?;
    let ldflags = env_flags(ctx, "LDFLAGS")?;
    for (language, env) in DARWIN_LANGUAGES {
        let compile = [env_flags(ctx, env)?, cppflags.clone()].concat();
        let link = [ldflags.clone(), compile.clone(), vec![DARWIN_RPATH.into()]].concat();
        let _ = writeln!(
            file,
            "{language}_args = {}\n{language}_link_args = {}",
            meson_array(compile.iter().chain(&target)),
            meson_array(link.iter().chain(&target))
        );
    }
    Ok(file)
}

fn meson_array<'a>(flags: impl IntoIterator<Item = &'a String>) -> String {
    let quoted = flags
        .into_iter()
        .map(|flag| format!("'{}'", escape_string(flag)))
        .collect::<Vec<_>>();
    format!("[{}]", quoted.join(", "))
}

fn checked_darwin_flags(
    option: &str,
    value: &str,
    arch: &str,
    min_os: &Version,
    sdk: Option<&Path>,
) -> Result<Vec<String>, Error> {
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
            "-mmacosx-version-min" | "-mmacos-version-min" => {
                if joined.and_then(macos_version).as_ref() != Some(min_os) {
                    return Err(invalid(format!(
                        "package argument {name} has value {joined:?}, but the toolchain selected {min_os}"
                    )));
                }
                continue;
            }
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
    Ok(flags)
}

fn setup_args(ctx: &BuildContext, cross: bool) -> Result<Vec<OsString>, Error> {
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
        let name = if cross {
            name
        } else {
            name.strip_prefix("build.").unwrap_or(name)
        };
        if let Some((arch, min_os)) = darwin {
            let (language, link) = name
                .strip_suffix("_link_args")
                .map(|lang| (lang, true))
                .or_else(|| name.strip_suffix("_args").map(|lang| (lang, false)))
                .unwrap_or(("", false));
            if DARWIN_LANGUAGES.iter().any(|&(lang, _)| lang == language) {
                let mut flags =
                    checked_darwin_flags(option, value, arch, min_os, ctx.darwin_sdk_path())?;
                if link {
                    flags.push(DARWIN_RPATH.into());
                }
                flags.extend(darwin_flags(arch, min_os, ctx.darwin_sdk_path())?);
                args.push(format!("-D{key}={}", meson_array(&flags)).into());
                continue;
            }
        }
        args.push(format!("-D{key}={value}").into());
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use crate::cmake::tests::context;

    use super::*;

    #[test]
    fn refuses_conflicting_darwin_compile_and_link_flags() {
        let sdk = Some(Path::new("/SDKs/macOS Test.sdk"));
        let min_os = Version::new(12, 3, 0);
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
                checked_darwin_flags(option, flags, "arm64", &min_os, sdk),
                Err(Error::ConfigureOption { option: key, reason })
                    if key == option && reason.contains(expected)
            ));
        }
        let same = "['-arch', 'arm64', '-mmacosx-version-min=12.3.0', '-isysroot', '/SDKs/macOS Test.sdk', '-g']";
        assert_eq!(
            meson_array(
                &checked_darwin_flags("meson.cpp_args", same, "arm64", &min_os, sdk).unwrap()
            ),
            same
        );
        assert!(
            checked_darwin_flags(
                "meson.c_args",
                "-mmacosx-version-min=12.3",
                "arm64",
                &min_os,
                sdk
            )
            .is_ok()
        );
    }

    #[test]
    fn package_flags_keep_darwin_compile_and_link_defaults() {
        let mut ctx = context(Path::new("unused"));
        ctx.toolchain.target = "x86_64-macos".parse().unwrap();
        ctx.toolchain.runtime = Some(boba_abi::CRuntime::Darwin {
            min_os: Version::new(12, 3, 0),
        });
        ctx.options
            .insert("meson.c_link_args".into(), "-Wl,-dead_strip".into());
        ctx.options.insert("meson.objcpp_args".into(), "-g".into());
        ctx.options
            .insert("meson.build.c_link_args".into(), "-Wl,-dead_strip".into());
        let args = setup_args(&ctx, true).unwrap();
        assert!(args.contains(&format!("-Dc_link_args=['-Wl,-dead_strip', '{DARWIN_RPATH}', '-arch', 'x86_64', '-mmacosx-version-min=12.3.0']").into()));
        assert!(args.contains(
            &"-Dobjcpp_args=['-g', '-arch', 'x86_64', '-mmacosx-version-min=12.3.0']".into()
        ));
        assert!(args.contains(&"-Dbuild.c_link_args=-Wl,-dead_strip".into()));
    }

    #[test]
    fn darwin_machine_file_declares_cross_host_and_flags_for_each_language() {
        let mut ctx = context(Path::new("unused"));
        let min_os = Version::new(13, 2, 0);
        ctx.toolchain.cc = "/sdk path/it's clang".into();
        ctx.toolchain.cxx = Some("clang++".into());
        ctx.toolchain.target = "x86_64-macos".parse().unwrap();
        ctx.toolchain.apple_sdk = Some(boba_toolchain::AppleSdk {
            path: "/SDKs/It's macOS.sdk".into(),
            version: Version::new(26, 5, 0),
            deployment_target: min_os.clone(),
            libtool: None,
        });
        let cross = darwin_machine_file(&ctx, "x86_64", &min_os, true).unwrap();
        assert!(cross.contains("[host_machine]\nsystem = 'darwin'\ncpu_family = 'x86_64'\ncpu = 'x86_64'\nendian = 'little'"));
        assert!(cross.contains("needs_exe_wrapper = true"));
        assert!(cross.contains("c = '/sdk path/it\\'s clang'\ncpp = 'clang++'\nobjc = '/sdk path/it\\'s clang'\nobjcpp = 'clang++'"));
        let flags = "'-arch', 'x86_64', '-mmacosx-version-min=13.2.0', '-isysroot', '/SDKs/It\\'s macOS.sdk'";
        for (language, _) in DARWIN_LANGUAGES {
            assert!(cross.contains(&format!("{language}_args = [{flags}]")));
            assert!(cross.contains(&format!(
                "{language}_link_args = ['{DARWIN_RPATH}', {flags}]"
            )));
        }
        let native = darwin_machine_file(&ctx, "x86_64", &min_os, false).unwrap();
        assert!(!native.contains("[host_machine]"));
        assert!(native.contains(&format!("objc_args = [{flags}]")));
        ctx.toolchain.apple_sdk = None;
        let native = darwin_machine_file(&ctx, "x86_64", &min_os, false).unwrap();
        assert!(!native.contains("-isysroot"));
    }
}
