use std::{collections::BTreeMap, ffi::OsString, path::Path, process::Command};

use crate::{BuildContext, Error};

pub(super) fn command(
    ctx: &BuildContext,
    bwrap: &Path,
    program: &Path,
    mut vars: BTreeMap<OsString, OsString>,
) -> Result<Command, Error> {
    let source = ctx.source_dir.canonicalize()?;
    let build = ctx.build_dir.canonicalize()?;
    let install = ctx.install_dir.canonicalize()?;
    let mut command = Command::new(bwrap);
    command.env_clear().args([
        "--die-with-parent",
        "--new-session",
        "--unshare-net",
        "--unshare-pid",
        "--unshare-ipc",
        "--cap-drop",
        "ALL",
        "--clearenv",
        "--dev",
        "/dev",
    ]);
    let system = [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/etc/alternatives",
        "/etc/ld.so.cache",
    ];
    for path in system {
        command.args(["--ro-bind-try", path, path]);
    }
    for tool in [
        Some(&ctx.toolchain.cc),
        ctx.toolchain.cxx.as_ref(),
        ctx.toolchain.archiver.as_ref(),
        ctx.toolchain.linker.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if !system.iter().any(|root| tool.starts_with(root)) {
            command.arg("--ro-bind").arg(tool).arg(tool);
        }
    }
    command.arg("--ro-bind").arg(&source).arg(&source);
    for prefix in &ctx.dependency_prefixes {
        command.arg("--ro-bind").arg(prefix).arg(prefix);
    }
    for dir in [&build, &install] {
        command.arg("--bind").arg(dir).arg(dir);
    }
    command
        .args(["--remount-ro", "/dev", "--remount-ro", "/", "--chdir"])
        .arg(&source);
    vars.insert("BOBA_BUILD_DIR".into(), build.as_os_str().into());
    vars.insert("BOBA_INSTALL_DIR".into(), install.into_os_string());
    for key in ["TMPDIR", "TMP", "TEMP"] {
        vars.insert(key.into(), build.as_os_str().into());
    }
    for (key, value) in vars {
        command.arg("--setenv").arg(key).arg(value);
    }
    command.arg("--").arg(program);
    Ok(command)
}
