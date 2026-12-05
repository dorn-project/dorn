use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use dorn_core::{Os, Version};
use dorn_toolchain::macos_version;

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
            let file = ctx.build_dir.join("dorn-cross.ini");
            fs::write(&file, linux_cross_file(ctx, arch)?)?;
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
            command.env("CC", &ctx.toolchain.cc);
            if let Some(cxx) = &ctx.toolchain.cxx {
                command.env("CXX", cxx);
            }
            if cross.is_some() {
                command.env_remove("PKG_CONFIG_PATH");
                if !ctx.env.vars.contains_key("PKG_CONFIG_PATH_FOR_BUILD") {
                    if let Some(path) = ctx.env.vars.get("PKG_CONFIG_PATH") {
                        command.env("PKG_CONFIG_PATH_FOR_BUILD", path);
                    }
                }
            } else {
                command.env(
                    "PKG_CONFIG_PATH",
                    std::env::join_paths(pkg_paths).map_err(io::Error::other)?,
                );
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
            let canonical = ctx.install_dir.canonicalize()?;
            repair_install_names(ctx, &ctx.install_dir, &canonical)?;
        }
        Ok(())
    }
}

fn linux_cross_file(ctx: &BuildContext, arch: &str) -> io::Result<String> {
    use std::fmt::Write;

    let pkg_config = ctx.env.find_program(Path::new("pkg-config"));
    let mut file = String::from("[binaries]\n");
    for (key, path) in [
        ("c", Some(&ctx.toolchain.cc)),
        ("cpp", ctx.toolchain.cxx.as_ref()),
        ("ar", ctx.toolchain.archiver.as_ref()),
        ("pkg-config", pkg_config.as_ref()),
    ] {
        if let Some(path) = path {
            writeln!(file, "{key} = {}", native_file_path(path)?).unwrap();
        }
    }
    let pkg_dirs = pkg_config_libdir(ctx)?;
    write!(file,
        "\n[properties]\nneeds_exe_wrapper = true\npkg_config_libdir = [{pkg_dirs}]\n\n[host_machine]\nsystem = 'linux'\ncpu_family = '{arch}'\ncpu = '{arch}'\nendian = 'little'\n"
    ).unwrap();
    Ok(file)
}

fn pkg_config_libdir(ctx: &BuildContext) -> io::Result<String> {
    // Meson ignores an empty list and would inherit the build machine's search path.
    if ctx.dependency_prefixes.is_empty() {
        return Ok("'/dev/null'".into());
    }
    Ok(ctx
        .dependency_prefixes
        .iter()
        .flat_map(|p| [p.join("lib/pkgconfig"), p.join("share/pkgconfig")])
        .map(|path| native_file_path(&path))
        .collect::<io::Result<Vec<_>>>()?
        .join(", "))
}

fn repair_install_names(ctx: &BuildContext, dir: &Path, canonical: &Path) -> Result<(), Error> {
    let relative_dir = dir
        .strip_prefix(&ctx.install_dir)
        .map_err(io::Error::other)?;
    let lib_rpath = if let Some(under_lib) = relative_dir
        .strip_prefix("lib")
        .ok()
        .filter(|path| !path.as_os_str().is_empty())
    {
        format!(
            "@loader_path{}",
            "/..".repeat(under_lib.components().count())
        )
    } else {
        format!(
            "@loader_path{}/lib",
            "/..".repeat(relative_dir.components().count())
        )
    };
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
            let loads = fs::read_to_string(ctx.build_dir.join("dorn-meson-load-commands.log"))?;
            let mut args = Vec::<OsString>::new();
            let mut changes = BTreeSet::new();
            let mut command = "";
            let mut has_default_rpath = false;
            let mut has_lib_rpath = false;
            let mut needs_rpath = false;
            for line in loads.lines().map(str::trim_start) {
                if let Some(value) = line.strip_prefix("cmd ") {
                    command = value;
                }
                if let Some((rpath, _)) = line
                    .strip_prefix("path ")
                    .and_then(|path| path.rsplit_once(" (offset "))
                    .filter(|_| command == "LC_RPATH")
                {
                    has_default_rpath |= rpath == DARWIN_LIB_RPATH;
                    has_lib_rpath |= rpath == lib_rpath;
                }
                let Some((old, _)) = line
                    .strip_prefix("name ")
                    .and_then(|name| name.rsplit_once(" (offset "))
                else {
                    continue;
                };
                let is_dependency = matches!(
                    command,
                    "LC_LOAD_DYLIB"
                        | "LC_LOAD_WEAK_DYLIB"
                        | "LC_REEXPORT_DYLIB"
                        | "LC_LOAD_UPWARD_DYLIB"
                        | "LC_LAZY_LOAD_DYLIB"
                );
                needs_rpath |= is_dependency && old.starts_with("@rpath/");
                let old_path = Path::new(old);
                let Ok(relative) = old_path
                    .strip_prefix(canonical)
                    .or_else(|_| old_path.strip_prefix(&ctx.install_dir))
                else {
                    continue;
                };
                let library = relative.strip_prefix("lib").ok();
                match command {
                    "LC_ID_DYLIB" if !args.iter().any(|arg| arg == "-id") => {
                        let new = format!("@rpath/{}", library.unwrap_or(relative).display());
                        args.extend(["-id".into(), new.into()]);
                    }
                    _ if is_dependency && changes.insert(old) => {
                        let new = if let Some(library) = library {
                            needs_rpath = true;
                            format!("@rpath/{}", library.display())
                        } else {
                            let depth = relative_dir.components().count();
                            format!("@loader_path/{}{}", "../".repeat(depth), relative.display())
                        };
                        args.extend(["-change".into(), old.into(), new.into()]);
                    }
                    _ => {}
                }
            }
            if has_default_rpath && lib_rpath != DARWIN_LIB_RPATH {
                if has_lib_rpath {
                    args.extend(["-delete_rpath".into(), DARWIN_LIB_RPATH.into()]);
                } else {
                    args.extend([
                        "-rpath".into(),
                        DARWIN_LIB_RPATH.into(),
                        lib_rpath.clone().into(),
                    ]);
                }
            } else if needs_rpath && !has_lib_rpath {
                args.extend(["-add_rpath".into(), lib_rpath.clone().into()]);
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
    machine_string(value)
}

fn machine_string(value: &str) -> io::Result<String> {
    // Meson doubles backslashes before parsing machine files.
    if value.contains(['\n', '\r']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "newline in Meson machine file value",
        ));
    }
    if !value.contains('\'') {
        return Ok(format!("'{value}'"));
    }
    if value.ends_with('\'') || value.contains("'''") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "apostrophes cannot be represented in a Meson machine file value",
        ));
    }
    let mut parts = Vec::new();
    let mut rest = value;
    while let Some(offset) = rest.find('\'') {
        let tail = &rest[offset..];
        let end = tail.find(|ch| ch != '\'').unwrap_or(tail.len());
        let next = tail[end..].chars().next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "trailing apostrophe in Meson machine file value",
            )
        })?;
        let end = offset + end + next.len_utf8();
        parts.push(format!("'''{}'''", &rest[..end]));
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        parts.push(format!("'{rest}'"));
    }
    Ok(parts.join(" + "))
}

fn escape_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

const DARWIN_LANGUAGES: [&str; 4] = ["c", "cpp", "objc", "objcpp"];

const DARWIN_LIB_RPATH: &str = "@loader_path/../lib";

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

fn darwin_machine_file(
    ctx: &BuildContext,
    arch: &str,
    min_os: &Version,
    cross: bool,
) -> io::Result<String> {
    let mut file = String::from("[binaries]\n");
    let cxx = ctx.toolchain.cxx.as_deref().unwrap_or(Path::new("c++"));
    let mut flags = darwin_flags(arch, min_os, ctx.darwin_sdk_path())?;
    flags.extend([
        "--start-no-unused-arguments".into(),
        format!("-Wl,-rpath,{DARWIN_LIB_RPATH}"),
        "--end-no-unused-arguments".into(),
    ]);
    for (language, compiler) in DARWIN_LANGUAGES.into_iter().zip([
        ctx.toolchain.cc.as_path(),
        cxx,
        ctx.toolchain.cc.as_path(),
        cxx,
    ]) {
        let compiler = compiler
            .to_str()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 Meson compiler path")
            })?
            .to_owned();
        let argv = std::iter::once(&compiler)
            .chain(&flags)
            .map(|value| machine_string(value))
            .collect::<io::Result<Vec<_>>>()?;
        let _ = writeln!(file, "{language} = [{}]", argv.join(", "));
    }
    if let Some(ar) = &ctx.toolchain.archiver {
        file.push_str(&format!("ar = {}\n", native_file_path(ar)?));
    }
    if cross {
        let cpu = if arch == "arm64" { "aarch64" } else { arch };
        let pkg_dirs = pkg_config_libdir(ctx)?;
        if let Some(pkg_config) = ctx.env.find_program(Path::new("pkg-config")) {
            file.push_str(&format!(
                "pkg-config = {}\n",
                native_file_path(&pkg_config)?
            ));
        }
        file.push_str(&format!(
            "\n[host_machine]\nsystem = 'darwin'\ncpu_family = '{cpu}'\ncpu = '{cpu}'\nendian = 'little'\n\n[properties]\nneeds_exe_wrapper = true\npkg_config_libdir = [{pkg_dirs}]\n"
        ));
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

fn parse_meson_array(value: &str) -> Option<Vec<String>> {
    let mut chars = value.strip_prefix('[')?.chars().peekable();
    let mut flags = Vec::new();
    loop {
        let quote = match chars.find(|ch| !ch.is_whitespace())? {
            ']' => return chars.all(char::is_whitespace).then_some(flags),
            quote @ ('\'' | '"') => quote,
            _ => return None,
        };
        let mut flag = String::new();
        loop {
            match chars.next()? {
                ch if ch == quote => break,
                '\\' => flag.push(match chars.next()? {
                    ch @ ('\\' | '\'' | '"') => ch,
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'a' => '\u{7}',
                    'v' => '\u{b}',
                    kind @ ('x' | 'u' | 'U') => {
                        let count = match kind {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let hex = (0..count)
                            .try_fold(0, |n, _| Some(n * 16 + chars.next()?.to_digit(16)?))?;
                        char::from_u32(hex)?
                    }
                    _ => return None,
                }),
                '\n' | '\r' => return None,
                ch => flag.push(ch),
            }
        }
        flags.push(flag);
        match chars.find(|ch| !ch.is_whitespace())? {
            ',' => {}
            ']' => return chars.all(char::is_whitespace).then_some(flags),
            _ => return None,
        }
    }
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
        parse_meson_array(value)
    } else {
        shlex::split(value)
    }
    .ok_or_else(|| invalid("expected a list of compiler arguments".into()))?;
    let mut remaining = flags.iter().map(String::as_str);
    let mut validated = Vec::new();
    while let Some(flag) = remaining.next() {
        let (name, joined) = flag
            .split_once('=')
            .map_or((flag, None), |(name, value)| (name, Some(value)));
        if matches!(name, "--target" | "-target") {
            let triple = joined.or_else(|| remaining.next());
            if !triple.is_some_and(|triple| matches_darwin_triple(triple, arch, min_os)) {
                return Err(invalid(format!(
                    "package argument {name} has value {triple:?}, but the toolchain selected {arch} macOS {min_os}"
                )));
            }
            validated.push(flag.to_owned());
            if let (None, Some(triple)) = (joined, triple) {
                validated.push(triple.to_owned());
            }
            continue;
        }
        if name == "-mtargetos" {
            if joined
                .and_then(|os| os.strip_prefix("macos"))
                .and_then(macos_version)
                .as_ref()
                != Some(min_os)
            {
                return Err(invalid(format!(
                    "package argument {name} has value {joined:?}, but the toolchain selected macOS {min_os}"
                )));
            }
            continue;
        }
        validated.push(flag.to_owned());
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
        if joined.is_none() && matches!(name, "-arch" | "-isysroot" | "--sysroot") {
            if let Some(value) = actual {
                validated.push(value.to_owned());
            }
        }
        if let Some(selected) = selected {
            if actual.map(OsStr::new) != Some(selected) {
                return Err(invalid(format!(
                    "package argument {name} has value {actual:?}, but the toolchain selected {selected:?}"
                )));
            }
        }
    }
    Ok(validated)
}

fn matches_darwin_triple(triple: &str, arch: &str, min_os: &Version) -> bool {
    let Some((cpu, os)) = triple.split_once("-apple-") else {
        return false;
    };
    if cpu != arch && !(cpu == "aarch64" && arch == "arm64") {
        return false;
    }
    if os == "darwin" {
        return true;
    }
    os.strip_prefix("macosx")
        .or_else(|| os.strip_prefix("macos"))
        .is_some_and(|version| {
            version.is_empty() || macos_version(version).as_ref() == Some(min_os)
        })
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
            let language = name
                .strip_suffix("_link_args")
                .or_else(|| name.strip_suffix("_args"));
            if language.is_some_and(|language| DARWIN_LANGUAGES.contains(&language)) {
                let flags =
                    checked_darwin_flags(option, value, arch, min_os, ctx.darwin_sdk_path())?;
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
    fn reads_meson_arrays_with_escaped_apostrophes() {
        let min_os = Version::new(12, 3, 0);
        let flags = r#"['-DQ=\'x\'', "-DS=hello, world", '-mmacosx-version-min=12.3',]"#;
        let checked =
            |flags: &str| checked_darwin_flags("meson.c_args", flags, "arm64", &min_os, None);
        let parsed = checked(flags).unwrap();
        assert_eq!(
            parsed,
            ["-DQ='x'", "-DS=hello, world", "-mmacosx-version-min=12.3"]
        );
        assert_eq!(checked(&meson_array(&parsed)).unwrap(), parsed);
        assert!(checked(r#"['-DQ=\'x\'', '\x2darch', 'x86_64']"#).is_err());
        assert!(checked(r#"['-DQ=\'x\'' '-arch', 123]"#).is_err());
        assert!(checked(r#"['-DQ=\'x\''] junk"#).is_err());
    }

    #[test]
    fn checks_explicit_darwin_targets_and_deployment_aliases() {
        let min_os = Version::new(12, 3, 0);
        for flag in [
            "--target=x86_64-apple-macos12.3",
            "-target arm64-apple-macos11.0",
            "--target arm64-apple-ios12.3",
            "-target=arm64-apple-macos12.3-simulator",
            "-mtargetos=macos11.0",
            "-mmacos-version-min=11.0",
            "--target",
        ] {
            assert!(
                matches!(
                    checked_darwin_flags("meson.objc_link_args", flag, "arm64", &min_os, None),
                    Err(Error::ConfigureOption { .. })
                ),
                "{flag}"
            );
        }
        for flags in [
            "--target=aarch64-apple-macos12.3",
            "-target arm64-apple-macosx12.3.0",
            "-mmacos-version-min=12.3",
        ] {
            assert_eq!(
                checked_darwin_flags("meson.c_args", flags, "arm64", &min_os, None).unwrap(),
                flags.split_whitespace().collect::<Vec<_>>()
            );
        }
        assert_eq!(
            checked_darwin_flags(
                "meson.c_args",
                "-g -mtargetos=macos12.3",
                "arm64",
                &min_os,
                None
            )
            .unwrap(),
            ["-g"]
        );
    }

    #[test]
    fn package_flags_keep_darwin_compile_and_link_defaults() {
        let mut ctx = context(Path::new("unused"));
        ctx.toolchain.target = "x86_64-macos".parse().unwrap();
        ctx.toolchain.runtime = Some(dorn_abi::CRuntime::Darwin {
            min_os: Version::new(12, 3, 0),
        });
        ctx.options
            .insert("meson.c_link_args".into(), "-Wl,-dead_strip".into());
        ctx.options.insert("meson.objcpp_args".into(), "-g".into());
        ctx.options
            .insert("meson.build.c_link_args".into(), "-Wl,-dead_strip".into());
        let args = setup_args(&ctx, true).unwrap();
        assert!(args.contains(&"-Dc_link_args=['-Wl,-dead_strip']".into()));
        assert!(args.contains(&"-Dobjcpp_args=['-g']".into()));
        assert!(args.contains(&"-Dbuild.c_link_args=-Wl,-dead_strip".into()));
    }

    #[test]
    fn darwin_machine_file_declares_cross_host_and_flags_for_each_language() {
        let mut ctx = context(Path::new("unused"));
        let min_os = Version::new(13, 2, 0);
        ctx.toolchain.cc = "/sdk path/it's clang".into();
        ctx.toolchain.cxx = Some("clang++".into());
        ctx.toolchain.target = "x86_64-macos".parse().unwrap();
        ctx.toolchain.apple_sdk = Some(dorn_toolchain::AppleSdk {
            path: "/SDKs/It's macOS.sdk".into(),
            version: Version::new(26, 5, 0),
            deployment_target: min_os.clone(),
            libtool: None,
        });
        let cross = darwin_machine_file(&ctx, "x86_64", &min_os, true).unwrap();
        assert!(cross.contains("[host_machine]\nsystem = 'darwin'\ncpu_family = 'x86_64'\ncpu = 'x86_64'\nendian = 'little'"));
        assert!(cross.contains("needs_exe_wrapper = true"));
        let pkg_dirs = [
            ("prefix a", "lib/pkgconfig"),
            ("prefix a", "share/pkgconfig"),
            ("prefix b", "lib/pkgconfig"),
            ("prefix b", "share/pkgconfig"),
        ]
        .map(|(prefix, dir)| format!("'{}'", Path::new(prefix).join(dir).display()))
        .join(", ");
        assert!(cross.contains(&format!("pkg_config_libdir = [{pkg_dirs}]")));
        let flags = "'-arch', 'x86_64', '-mmacosx-version-min=13.2.0', '-isysroot', '''/SDKs/It's''' + ' macOS.sdk'";
        for (language, compiler) in DARWIN_LANGUAGES.into_iter().zip([
            "'''/sdk path/it's''' + ' clang'",
            "'clang++'",
            "'''/sdk path/it's''' + ' clang'",
            "'clang++'",
        ]) {
            assert!(cross.contains(&format!("{language} = [{compiler}, {flags}, '--start-no-unused-arguments', '-Wl,-rpath,{DARWIN_LIB_RPATH}', '--end-no-unused-arguments']")));
        }
        assert!(!cross.contains("[built-in options]"));
        let native = darwin_machine_file(&ctx, "x86_64", &min_os, false).unwrap();
        assert!(!native.contains("[host_machine]"));
        assert!(!native.contains("pkg_config_libdir"));
        assert!(native.contains(&format!(
            "objc = ['''/sdk path/it's''' + ' clang', {flags},"
        )));
        ctx.toolchain.apple_sdk = None;
        let native = darwin_machine_file(&ctx, "x86_64", &min_os, false).unwrap();
        assert!(!native.contains("-isysroot"));
    }
}
