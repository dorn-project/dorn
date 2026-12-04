use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use crate::{BuildBackend, BuildContext, Error, cmake::run};

pub struct MesonBackend;

impl BuildBackend for MesonBackend {
    fn name(&self) -> &'static str {
        "meson"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        let mut args = setup_args(ctx);
        let cross = ctx.cross_arch()?;
        if let Some(arch) = cross {
            fs::create_dir_all(&ctx.build_dir)?;
            let file = ctx.build_dir.join("boba-cross.ini");
            fs::write(&file, cross_file(ctx, arch))?;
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
        run(ctx, "meson", "configure", args, |command| {
            command.env("CC", &ctx.toolchain.cc).env(
                "PKG_CONFIG_PATH",
                std::env::join_paths(pkg_paths).map_err(io::Error::other)?,
            );
            if let Some(cxx) = &ctx.toolchain.cxx {
                command.env("CXX", cxx);
            }
            if cross.is_some() {
                command.env_remove("PKG_CONFIG_PATH");
            }
            if let boba_abi::CRuntime::Darwin { min_os } = &ctx.abi.c_runtime {
                command.env("MACOSX_DEPLOYMENT_TARGET", min_os.to_string());
            }
            if ctx.toolchain.target.os == boba_core::Os::Linux {
                let ldflags = ctx.env.vars.get("LDFLAGS").map_or("", String::as_str);
                command.env("LDFLAGS", format!("{ldflags} '-Wl,-rpath,$ORIGIN/../lib'"));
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

fn cross_file(ctx: &BuildContext, arch: &str) -> String {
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
