use std::{error::Error as StdError, io, process::ExitCode};

use crate::{Error, config::ColorChoice};

pub fn should_use_color(choice: ColorChoice, is_terminal: bool) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => is_terminal,
    }
}

pub fn exit_code(error: &Error) -> ExitCode {
    match error {
        Error::Unimplemented(_) => ExitCode::from(2),
        _ => ExitCode::FAILURE,
    }
}

pub fn render_error(error: &Error, color: bool) -> String {
    let mut out = String::new();
    let (err_label, cause_label, hint_label) = if color {
        (
            "\x1b[1;31merror:\x1b[0m",
            "\x1b[33mcaused by:\x1b[0m",
            "\x1b[1;36mhint:\x1b[0m",
        )
    } else {
        ("error:", "caused by:", "hint:")
    };

    let top = error.to_string();
    out.push_str(&format!("{err_label} {top}\n"));

    let mut current = error.source();
    let mut prev = top;
    while let Some(source) = current {
        let msg = source.to_string();
        if msg != prev && !prev.contains(&msg) {
            out.push_str(&format!("  {cause_label} {msg}\n"));
            prev = msg;
        }
        current = source.source();
    }

    if let Some(hint) = hint_for(error) {
        out.push_str(&format!("  {hint_label} {hint}\n"));
    }
    out
}

pub fn hint_for(error: &Error) -> Option<String> {
    match error {
        Error::Unimplemented(_) => {
            Some("see ROADMAP.md for planned commands and current alternatives".into())
        }
        Error::ManifestExists(_) => Some(
            "remove the existing dorn.toml or pass another directory to `dorn init <dir>`".into(),
        ),
        Error::MissingLock(_) => Some(
            "run `dorn lock` to create dorn.lock, or `dorn install` to lock and install".into(),
        ),
        Error::LockWouldChange(_) => {
            Some("run `dorn lock` without `--locked` to update dorn.lock".into())
        }
        Error::MissingCache => Some(
            "pass `--cache-dir <PATH>`, set `DORN_HOME`, or set `cache-dir` in config.toml".into(),
        ),
        Error::MissingSourceChecksum(_) => {
            Some("run `dorn lock` to refresh locked source checksums".into())
        }
        Error::NoToolchain { .. } => Some(
            "install a C/C++ compiler for the target or set CC/CXX, then run `dorn toolchain list`"
                .into(),
        ),
        Error::UnsupportedBackend { .. } => {
            Some("supported build backends are cmake, meson, autotools, msbuild, and recipe".into())
        }
        Error::Config { .. } => {
            Some("supported keys in config.toml are `cache-dir`, `offline`, and `color`".into())
        }
        Error::RegistryConfig(msg) => {
            if msg.contains("[cache]") || msg.contains("remote") {
                Some("configure `[cache]` with `remote` and `trusted-keys` in dorn.toml".into())
            } else {
                Some("check the `[registries]` table in dorn.toml".into())
            }
        }
        Error::Io { path, source, .. } => match source.kind() {
            io::ErrorKind::NotFound if path.file_name().is_some_and(|n| n == "dorn.toml") => Some(
                "run `dorn init` to create a manifest, or pass `--manifest-path <PATH>`".into(),
            ),
            io::ErrorKind::NotFound => Some("verify that the file or directory path exists".into()),
            io::ErrorKind::PermissionDenied => {
                Some("check file and directory permissions for this path".into())
            }
            _ => None,
        },
        Error::Registry(err) => {
            let msg = err.to_string();
            if msg.contains("signature") {
                Some("verify `.toml.sig` files and `trusted-keys` pins in dorn.toml".into())
            } else if msg.contains("checksum") {
                Some(
                    "the archive digest did not match the lockfile; verify the source or relock"
                        .into(),
                )
            } else if msg.contains("offline") {
                Some("re-run without `--offline` to download missing metadata or archives".into())
            } else {
                Some("check registry connectivity and `[registries]` entries in dorn.toml".into())
            }
        }
        Error::Resolver(_) => Some(
            "check dependency version requirements and target compatibility in dorn.toml".into(),
        ),
        Error::Lock(_) => Some(
            "inspect dorn.lock for syntax or version issues, or regenerate with `dorn lock`".into(),
        ),
        Error::Cas(_) => Some("run `dorn cache verify` to check CAS integrity".into()),
        Error::Install(err) => {
            let msg = err.to_string();
            if msg.contains("invalid install path") {
                Some("pass an absolute path to `--prefix` (for example, `/opt/dorn-prefix`)".into())
            } else if msg.contains("modified") || msg.contains("drift") {
                Some("run `dorn install --verify` to inspect modified files".into())
            } else {
                None
            }
        }
        Error::Build(err) => match err.as_ref() {
            dorn_build::Error::ProgramNotFound(tool) => {
                Some(format!("install `{tool}` and ensure it is on PATH"))
            }
            _ => {
                let msg = err.to_string();
                if msg.contains("bubblewrap") || msg.contains("sandbox") {
                    Some(sandbox_hint(std::env::consts::OS).into())
                } else {
                    Some(
                        "re-run with `-v` or inspect `dorn-*.log` in the build directory for compiler output"
                            .into(),
                    )
                }
            }
        },
        Error::Manifest(_) => Some("check `dorn.toml` syntax and field names".into()),
        Error::PackageName(_)
        | Error::Toolchain(_)
        | Error::Planner(_)
        | Error::Json(_)
        | Error::Migration(_) => None,
    }
}

fn sandbox_hint(os: &str) -> &'static str {
    match os {
        "linux" => "install bubblewrap (`bwrap`) or opt in explicitly with `--allow-unsandboxed`",
        "macos" => {
            "ensure `sandbox-exec` is available and permits the build step, or opt in explicitly with `--allow-unsandboxed`"
        }
        _ => {
            "recipe sandboxing is unavailable on this platform; opt in explicitly with `--allow-unsandboxed`"
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn renders_plain_and_colored_errors_with_hints() {
        let err = Error::MissingLock(PathBuf::from("dorn.lock"));
        let plain = render_error(&err, false);
        assert!(plain.contains("error: lockfile \"dorn.lock\" is missing"));
        assert!(plain.contains("hint: run `dorn lock`"));
        assert!(!plain.contains("\x1b["));

        let colored = render_error(&err, true);
        assert!(colored.contains("\x1b[1;31merror:\x1b[0m"));
        assert!(colored.contains("\x1b[1;36mhint:\x1b[0m"));
    }

    #[test]
    fn renders_not_found_manifest_hint() {
        let err = Error::Io {
            action: "read",
            path: PathBuf::from("dorn.toml"),
            source: io::Error::new(io::ErrorKind::NotFound, "no such file"),
        };
        let rendered = render_error(&err, false);
        assert!(rendered.contains("hint: run `dorn init`"));
    }

    #[test]
    fn exit_codes_distinguish_unimplemented() {
        assert_eq!(exit_code(&Error::Unimplemented("stats")), ExitCode::from(2));
        assert_eq!(exit_code(&Error::MissingCache), ExitCode::FAILURE);
    }

    #[test]
    fn sandbox_hints_are_platform_specific() {
        assert!(sandbox_hint("linux").contains("bubblewrap"));
        assert!(sandbox_hint("macos").contains("sandbox-exec"));
        assert!(!sandbox_hint("macos").contains("bubblewrap"));
        assert!(sandbox_hint("windows").contains("--allow-unsandboxed"));
        assert!(!sandbox_hint("windows").contains("bubblewrap"));
    }

    #[test]
    fn missing_build_tool_hint_mentions_path() {
        let err = Error::Build(Box::new(dorn_build::Error::ProgramNotFound("cmake")));
        let rendered = render_error(&err, false);
        assert!(rendered.contains("install `cmake` and ensure it is on PATH"));
    }
}
