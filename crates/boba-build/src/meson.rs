use std::{
    ffi::OsString,
    fs, io,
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
        let mut args = setup_args(ctx);
        let darwin = ctx.darwin_target();
        if let Some((arch, min_os)) = darwin {
            let file = ctx.build_dir.with_extension("darwin.ini");
            let c = darwin_compiler(&ctx.toolchain.cc, arch, min_os)?;
            let cpp = darwin_compiler(
                ctx.toolchain.cxx.as_deref().unwrap_or(Path::new("c++")),
                arch,
                min_os,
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
        )
    }
}

fn darwin_compiler(compiler: &Path, arch: &str, min_os: &boba_core::Version) -> io::Result<String> {
    let compiler = compiler
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 Meson compiler path"))?
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    Ok(format!(
        "['{compiler}', '-arch', '{arch}', '-mmacosx-version-min={min_os}']"
    ))
}

fn setup_args(ctx: &BuildContext) -> Vec<OsString> {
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
    args.extend(ctx.options.iter().filter_map(|(key, value)| {
        key.strip_prefix("meson.")
            .map(|key| format!("-D{key}={value}").into())
    }));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darwin_native_file_compiler_keeps_path_and_target_arguments_separate() {
        assert_eq!(
            darwin_compiler(
                Path::new("/sdk path/it's clang"),
                "x86_64",
                &boba_core::Version::new(13, 2, 0)
            )
            .unwrap(),
            "['/sdk path/it\\'s clang', '-arch', 'x86_64', '-mmacosx-version-min=13.2.0']"
        );
    }
}
