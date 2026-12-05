use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use boba_build::ide;
use boba_core::Target;
use boba_planner::{Action, PlannedUnit};
use boba_toolchain::ProbeEnv;

use crate::{Error, paths::CachePaths};

fn io_error(action: &'static str, path: &Path, source: io::Error) -> Error {
    Error::Io {
        action,
        path: path.into(),
        source,
    }
}

fn publish(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Error> {
    let path = dir.join(name);
    fs::create_dir_all(dir).map_err(|error| io_error("create directory", dir, error))?;
    let mut temp =
        tempfile::NamedTempFile::new_in(dir).map_err(|error| io_error("create", &path, error))?;
    temp.write_all(bytes)
        .map_err(|error| io_error("write", &path, error))?;
    temp.persist(&path)
        .map_err(|error| io_error("publish", &path, error.error))?;
    Ok(())
}

/// Writes `.boba/targets/<target>/` IDE files; the host target also refreshes the legacy
/// `.boba/compile_commands.json` and `.boba/compile_flags.txt`.
pub(crate) fn export(
    manifest: &Path,
    paths: &CachePaths,
    target: &Target,
    profile: &str,
    units: &[PlannedUnit],
) -> Result<(), Error> {
    let mut entries = Vec::new();
    for unit in units {
        let path = paths
            .build
            .join(unit.key.hex())
            .join("build/compile_commands.json");
        match fs::read(&path) {
            Ok(bytes) => entries.extend(serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if matches!(unit.action, Action::FetchBinary { .. }) {
                    eprintln!(
                        "warning: no local compile commands for {}",
                        unit.package.name
                    );
                }
            }
            Err(error) => return Err(io_error("read", &path, error)),
        }
    }
    entries.sort_by_cached_key(|entry| {
        (
            entry["file"].as_str().unwrap_or_default().to_owned(),
            entry.to_string(),
        )
    });
    entries.dedup();
    let mut database = serde_json::to_vec_pretty(&entries)?;
    database.push(b'\n');
    let root = super::lock::project_dir(manifest).join(".boba");
    let root = std::path::absolute(&root).map_err(|error| io_error("resolve", &root, error))?;
    let prefix = super::install::default_prefix(&root, target);
    let include = prefix.join("include");
    let host = Target::host();
    if *target == host {
        publish(&root, "compile_commands.json", &database)?;
        publish(
            &root,
            "compile_flags.txt",
            ide::compile_flags(None, &include).as_bytes(),
        )?;
    }
    let env = ProbeEnv::from_process();
    // Projects without source dependencies may have no toolchain; export what needs none.
    let toolchain = super::build::toolchain(&env, target).ok();
    let info = match &toolchain {
        Some(toolchain) => ide::probe_compiler(toolchain, &env).map_err(Box::new)?,
        None => None,
    };
    let targets = root.join("targets");
    let dir = targets.join(target.to_string());
    publish(&dir, "compile_commands.json", &database)?;
    publish(
        &dir,
        "compile_flags.txt",
        ide::compile_flags(info.as_ref(), &include).as_bytes(),
    )?;
    let Some(toolchain) = toolchain else {
        return Ok(());
    };
    let cmake =
        ide::cmake_toolchain(&host, &toolchain, info.as_ref(), &prefix).map_err(Box::new)?;
    publish(&dir, "toolchain.cmake", cmake.as_bytes())?;
    publish(
        &dir,
        "CMakePresets.json",
        ide::cmake_presets(&host, target, profile, &prefix).as_bytes(),
    )?;
    let mut includes = Vec::new();
    for entry in fs::read_dir(&targets).map_err(|error| io_error("read", &targets, error))? {
        let entry = entry.map_err(|error| io_error("read", &targets, error))?;
        if entry.path().join("CMakePresets.json").is_file() {
            includes.push(format!(
                "targets/{}/CMakePresets.json",
                entry.file_name().to_string_lossy()
            ));
        }
    }
    includes.sort();
    publish(
        &root,
        "CMakePresets.json",
        ide::cmake_preset_index(&includes).as_bytes(),
    )
}
