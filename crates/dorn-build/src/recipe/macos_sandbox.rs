use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fmt::Write,
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
};

use crate::{BuildContext, Error};

pub(super) const LAUNCHER: &str = "/usr/bin/sandbox-exec";

const BASE_PROFILE: &str = r#"
(version 1)
(deny default)
(allow process-exec process-fork sysctl-read file-read-metadata)
(allow file-read*
    (literal "/" "/dev/null"
        "/private/var/db/xcode_select_link" "/private/var/select/developer_dir"
        "/Library/Preferences/com.apple.dt.Xcode.plist")
    (subpath "/bin" "/sbin" "/usr" "/System/Library"))
(allow file-write-data (literal "/dev/null"))
"#;

fn allow_path(
    command: &mut Command,
    profile: &mut String,
    index: usize,
    operation: &str,
    filter: &str,
    path: &Path,
) {
    let name = format!("PATH_{index}");
    let mut parameter = OsString::from(format!("{name}="));
    parameter.push(path);
    command.arg("-D").arg(parameter);
    let _ = writeln!(profile, "(allow {operation} ({filter} (param \"{name}\")))");
}

fn seed_xcrun_cache(build: &Path, developer: &Path, sdk: &Path) -> Result<(), Error> {
    let destination = build.join("xcrun_db");
    if destination.try_exists()? {
        return Ok(());
    }
    let xcrun = |args: &[&str]| {
        let output = Command::new("/usr/bin/xcrun")
            .current_dir(developer)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("DEVELOPER_DIR", developer)
            .env("SDKROOT", sdk)
            .args(args)
            .output()?;
        if !output.status.success() {
            return Err(Error::Recipe(format!(
                "xcrun {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(output.stdout)
    };
    for compiler in ["clang", "clang++"] {
        xcrun(&["--find", compiler])?;
    }
    let path = xcrun(&["--show-cache-path"])?;
    let path = Path::new(OsStr::from_bytes(path.strip_suffix(b"\n").unwrap_or(&path)));
    let mut source = match File::open(path) {
        Ok(source) => source,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let mut cache = tempfile::NamedTempFile::new_in(build)?;
    io::copy(&mut source, &mut cache)?;
    cache
        .persist_noclobber(destination)
        .map_err(|err| err.error)?;
    Ok(())
}

pub(super) fn command(
    ctx: &BuildContext,
    program: &Path,
    mut vars: BTreeMap<OsString, OsString>,
) -> Result<Command, Error> {
    let source = ctx.source_dir.canonicalize()?;
    let build = ctx.build_dir.canonicalize()?;
    let install = ctx.install_dir.canonicalize()?;
    let mut command = Command::new(LAUNCHER);
    let mut profile = BASE_PROFILE.to_owned();
    let mut index = 0;
    let mut allow = |operation, filter, path: &Path| {
        allow_path(&mut command, &mut profile, index, operation, filter, path);
        index += 1;
    };
    for dir in [&build, &install] {
        allow("file-read* file-write*", "subpath", dir);
    }
    allow("file-read*", "subpath", &source);
    for prefix in &ctx.dependency_prefixes {
        allow("file-read*", "subpath", &prefix.canonicalize()?);
    }
    for tool in [
        Some(&ctx.toolchain.cc),
        ctx.toolchain.cxx.as_ref(),
        ctx.toolchain.archiver.as_ref(),
        ctx.toolchain.linker.as_ref(),
        ctx.toolchain
            .apple_sdk
            .as_ref()
            .and_then(|sdk| sdk.libtool.as_ref()),
    ]
    .into_iter()
    .flatten()
    {
        allow("file-read*", "literal", &tool.canonicalize()?);
    }
    if let Some(sdk) = ctx.darwin_sdk_path() {
        allow("file-read*", "subpath", &sdk.canonicalize()?);
    }
    let mut select = Command::new("/usr/bin/xcode-select");
    select.arg("-p").env_clear();
    if let Some(dir) = ctx.env.vars.get("DEVELOPER_DIR") {
        select.env("DEVELOPER_DIR", dir);
    }
    if let Some(output) = select
        .output()
        .ok()
        .filter(|output| output.status.success())
    {
        let bytes = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
        let developer = Path::new(OsStr::from_bytes(bytes)).canonicalize()?;
        // xcrun also needs the Xcode bundle's Info.plist and frameworks.
        let root = if developer.ends_with("Contents/Developer") {
            developer.parent().unwrap_or(&developer)
        } else {
            &developer
        };
        allow("file-read*", "subpath", root);
        if let Some(sdk) = ctx.darwin_sdk_path() {
            // xcrun falls back to TMPDIR under Seatbelt; a cache miss starts xcodebuild.
            seed_xcrun_cache(&build, &developer, sdk)?;
            vars.entry("DEVELOPER_DIR".into())
                .or_insert_with(|| developer.as_os_str().into());
            vars.entry("SDKROOT".into())
                .or_insert_with(|| sdk.as_os_str().into());
        }
    }
    vars.insert("DORN_BUILD_DIR".into(), build.as_os_str().into());
    vars.insert("DORN_INSTALL_DIR".into(), install.into_os_string());
    vars.insert("TMPDIR".into(), build.join("").into_os_string());
    for key in ["TMP", "TEMP"] {
        vars.insert(key.into(), build.as_os_str().into());
    }
    command
        .current_dir(source)
        .env_clear()
        .envs(vars)
        .arg("-p")
        .arg(profile)
        .arg("--")
        .arg(program);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_paths_are_parameters_not_scheme_source() {
        let path = Path::new(r#"/private/tmp/a "quoted" \path=(allow default)"#);
        let mut command = Command::new(LAUNCHER);
        let mut profile = String::new();
        allow_path(&mut command, &mut profile, 0, "file-read*", "subpath", path);
        assert_eq!(profile, "(allow file-read* (subpath (param \"PATH_0\")))\n");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "-D",
                r#"PATH_0=/private/tmp/a "quoted" \path=(allow default)"#
            ]
        );
    }
}
