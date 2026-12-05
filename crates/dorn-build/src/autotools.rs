use crate::{BuildBackend, BuildContext, Error};

pub struct AutotoolsBackend;

impl AutotoolsBackend {
    pub fn supports_target(target: &dorn_core::Target) -> bool {
        target.os != dorn_core::Os::Windows
    }
}

impl BuildBackend for AutotoolsBackend {
    fn name(&self) -> &'static str {
        "autotools"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        platform(ctx)?;
        #[cfg(unix)]
        {
            use std::{ffi::OsString, io};

            let mut args = vec![
                ctx.source_dir.join("configure").into_os_string(),
                "--prefix".into(),
                ctx.install_dir.clone().into_os_string(),
                "--disable-shared".into(),
                "--enable-static".into(),
            ];
            args.extend(ctx.options.iter().filter_map(|(key, value)| {
                let flag = key.strip_prefix("autotools.")?;
                Some(OsString::from(if value.is_empty() {
                    format!("--{flag}")
                } else {
                    format!("--{flag}={value}")
                }))
            }));
            let cross = ctx.cross_arch()?.is_some();
            if cross {
                if ctx.toolchain.target.os != dorn_core::Os::Linux {
                    return Err(Error::UnsupportedCross {
                        host: ctx.host.to_string(),
                        target: ctx.toolchain.target.to_string(),
                    });
                }
                args.extend([
                    format!("--build={}", ctx.host).into(),
                    format!("--host={}", ctx.toolchain.target).into(),
                ]);
            }
            crate::cmake::run(ctx, "sh", "configure", args, |cmd| {
                let mut pkg_config: Vec<_> = ctx
                    .dependency_prefixes
                    .iter()
                    .flat_map(|p| [p.join("lib/pkgconfig"), p.join("share/pkgconfig")])
                    .collect();
                if let Some(paths) = ctx.env.vars.get("PKG_CONFIG_PATH").filter(|_| !cross) {
                    pkg_config.extend(std::env::split_paths(paths));
                }
                let flags = if ctx.profile.eq_ignore_ascii_case("debug") {
                    "-O0 -g"
                } else {
                    "-O2"
                };
                let mut flags = flags.to_owned();
                if let Some((_, min_os)) = ctx.darwin_target() {
                    flags.push_str(&format!(" -mmacosx-version-min={min_os}"));
                }
                cmd.current_dir(&ctx.build_dir)
                    .env("CC", &ctx.toolchain.cc)
                    .env("CFLAGS", &flags)
                    .env("CXXFLAGS", &flags)
                    .env(
                        "PKG_CONFIG_PATH",
                        std::env::join_paths(pkg_config).map_err(io::Error::other)?,
                    );
                if let Some(cxx) = &ctx.toolchain.cxx {
                    cmd.env("CXX", cxx);
                } else if cross {
                    cmd.env("CXX", "no");
                }
                if cross {
                    cmd.env("PKG_CONFIG_LIBDIR", "");
                    if let Some(ar) = &ctx.toolchain.archiver {
                        cmd.env("AR", ar);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    fn build(&self, ctx: &BuildContext) -> Result<(), Error> {
        make(ctx, ["-j".into(), ctx.jobs.to_string().into()], "build")
    }

    fn install(&self, ctx: &BuildContext) -> Result<(), Error> {
        make(ctx, ["install".into(), "DESTDIR=".into()], "install")
    }
}

fn platform(ctx: &BuildContext) -> Result<(), Error> {
    if !cfg!(unix) || !AutotoolsBackend::supports_target(&ctx.toolchain.target) {
        return Err(Error::UnsupportedPlatform("autotools"));
    }
    Ok(())
}

fn make<const N: usize>(
    ctx: &BuildContext,
    args: [std::ffi::OsString; N],
    phase: &'static str,
) -> Result<(), Error> {
    platform(ctx)?;
    crate::cmake::run(ctx, "make", phase, args, |cmd| {
        cmd.current_dir(&ctx.build_dir);
        Ok(())
    })
}
