use std::{
    ffi::OsString,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use clap::ValueEnum;
use dorn_core::{Os, Target};
use serde::{Deserialize, Serialize};

use crate::{Error, paths::CachePaths};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorChoice {
    #[default]
    Auto,
    Always,
    Never,
}

impl fmt::Display for ColorChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Never => "never",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ValueSource {
    Cli,
    Env,
    ConfigFile,
    Default,
}

impl fmt::Display for ValueSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cli => "cli",
            Self::Env => "env",
            Self::ConfigFile => "config-file",
            Self::Default => "default",
        })
    }
}

/// Per-user configuration loaded from `config.toml`.
///
/// Resolution strategy is intentionally omitted: Dorn's solver is automatic.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct UserConfig {
    pub cache_dir: Option<PathBuf>,
    pub offline: Option<bool>,
    pub color: Option<ColorChoice>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoadedConfig {
    pub path: Option<PathBuf>,
    pub loaded: bool,
    pub values: UserConfig,
}

#[derive(Clone, Debug, Serialize)]
pub struct EffectiveConfig {
    pub version: &'static str,
    pub host: String,
    pub config_path: Option<PathBuf>,
    pub config_loaded: bool,
    pub cache_root: Option<PathBuf>,
    pub cache_source: ValueSource,
    pub cas_dir: Option<PathBuf>,
    pub binary_cache_dir: Option<PathBuf>,
    pub offline: bool,
    pub offline_source: ValueSource,
    pub color: ColorChoice,
    pub color_source: ValueSource,
}

/// Resolve the user configuration file path for the given OS and environment.
///
/// Precedence:
/// 1. `DORN_CONFIG` (if set and non-empty)
/// 2. Linux: `$XDG_CONFIG_HOME/dorn/config.toml` (if absolute), else `$HOME/.config/dorn/config.toml`
/// 3. macOS: `$HOME/Library/Application Support/dorn/config.toml`
/// 4. Windows: `%APPDATA%\dorn\config.toml`
pub fn config_path(os: &Os, var: impl Fn(&str) -> Option<OsString>) -> Option<(PathBuf, bool)> {
    let read = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(explicit) = read("DORN_CONFIG") {
        return Some((explicit, true));
    }
    let base = match os {
        Os::Linux => read("XDG_CONFIG_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| read("HOME").map(|h| h.join(".config"))),
        Os::Macos => read("HOME").map(|h| h.join("Library").join("Application Support")),
        Os::Windows => read("APPDATA"),
        Os::Other(_) => None,
    }?;
    Some((base.join("dorn").join("config.toml"), false))
}

pub fn load(os: &Os, var: impl Fn(&str) -> Option<OsString>) -> Result<LoadedConfig, Error> {
    let Some((path, explicit)) = config_path(os, var) else {
        return Ok(LoadedConfig {
            path: None,
            loaded: false,
            values: UserConfig::default(),
        });
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound && !explicit => {
            return Ok(LoadedConfig {
                path: Some(path),
                loaded: false,
                values: UserConfig::default(),
            });
        }
        Err(source) => {
            return Err(Error::Io {
                action: "read config",
                path,
                source,
            });
        }
    };
    let values = toml::from_str::<UserConfig>(&text).map_err(|err| Error::Config {
        path: path.clone(),
        message: err.to_string(),
    })?;
    Ok(LoadedConfig {
        path: Some(path),
        loaded: true,
        values,
    })
}

pub fn resolve_offline(
    cli_offline: bool,
    config: &UserConfig,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<(bool, ValueSource), Error> {
    if cli_offline {
        return Ok((true, ValueSource::Cli));
    }
    if let Some(raw) = var("DORN_OFFLINE").filter(|v| !v.is_empty()) {
        let value = raw.to_string_lossy().trim().to_ascii_lowercase();
        let parsed = match value.as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => {
                return Err(Error::Config {
                    path: PathBuf::from("DORN_OFFLINE"),
                    message: format!(
                        "invalid boolean value {value:?} (expected 1/true/yes or 0/false/no)"
                    ),
                });
            }
        };
        return Ok((parsed, ValueSource::Env));
    }
    if let Some(offline) = config.offline {
        return Ok((offline, ValueSource::ConfigFile));
    }
    Ok((false, ValueSource::Default))
}

pub fn resolve_color(
    cli_color: Option<ColorChoice>,
    config: &UserConfig,
    var: impl Fn(&str) -> Option<OsString>,
) -> (ColorChoice, ValueSource) {
    if let Some(choice) = cli_color {
        return (choice, ValueSource::Cli);
    }
    if var("NO_COLOR").is_some_and(|v| !v.is_empty()) {
        return (ColorChoice::Never, ValueSource::Env);
    }
    if var("CLICOLOR_FORCE").is_some_and(|v| !v.is_empty() && v != "0") {
        return (ColorChoice::Always, ValueSource::Env);
    }
    if let Some(choice) = config.color {
        return (choice, ValueSource::ConfigFile);
    }
    (ColorChoice::Auto, ValueSource::Default)
}

pub fn resolve_cache_paths(
    cli_cache_dir: Option<&Path>,
    config: &UserConfig,
    os: &Os,
    var: impl Fn(&str) -> Option<OsString>,
) -> (Option<CachePaths>, ValueSource) {
    if let Some(path) = cli_cache_dir {
        return (CachePaths::resolve(Some(path), os, &var), ValueSource::Cli);
    }
    if var("DORN_HOME").is_some_and(|v| !v.is_empty()) {
        return (CachePaths::resolve(None, os, &var), ValueSource::Env);
    }
    if let Some(path) = config.cache_dir.as_deref() {
        return (
            CachePaths::resolve(Some(path), os, &var),
            ValueSource::ConfigFile,
        );
    }
    (CachePaths::resolve(None, os, var), ValueSource::Default)
}

impl EffectiveConfig {
    pub fn build(
        host: &Target,
        loaded: &LoadedConfig,
        cache: (Option<CachePaths>, ValueSource),
        offline: (bool, ValueSource),
        color: (ColorChoice, ValueSource),
    ) -> Self {
        let (cache_paths, cache_source) = cache;
        Self {
            version: env!("CARGO_PKG_VERSION"),
            host: host.to_string(),
            config_path: loaded.path.clone(),
            config_loaded: loaded.loaded,
            cache_root: cache_paths.as_ref().map(|p| p.root.clone()),
            cache_source,
            cas_dir: cache_paths.as_ref().map(|p| p.cas.clone()),
            binary_cache_dir: cache_paths.as_ref().map(|p| p.binary_cache.clone()),
            offline: offline.0,
            offline_source: offline.1,
            color: color.0,
            color_source: color.1,
        }
    }

    pub fn format_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("version: {}\n", self.version));
        out.push_str(&format!("host: {}\n", self.host));
        match &self.config_path {
            Some(path) => {
                let status = if self.config_loaded {
                    "loaded"
                } else {
                    "not found"
                };
                out.push_str(&format!("config: {} ({status})\n", path.display()));
            }
            None => out.push_str("config: <unresolved>\n"),
        }
        match &self.cache_root {
            Some(root) => {
                out.push_str(&format!(
                    "cache-dir: {} (source: {})\n",
                    root.display(),
                    self.cache_source
                ));
            }
            None => out.push_str("cache-dir: <unresolved>\n"),
        }
        out.push_str(&format!(
            "offline: {} (source: {})\n",
            self.offline, self.offline_source
        ));
        out.push_str(&format!(
            "color: {} (source: {})\n",
            self.color, self.color_source
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_example_covers_user_config() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/configuration.md");
        let reference = std::fs::read_to_string(path).unwrap();
        let (_, section) = reference.split_once("## Supported keys").unwrap();
        let (_, example) = section.split_once("```toml").unwrap();
        let (example, _) = example.split_once("```").unwrap();
        let UserConfig {
            cache_dir,
            offline,
            color,
        } = toml::from_str(example).unwrap();
        assert!(cache_dir.is_some() && offline.is_some() && color.is_some());
    }

    #[test]
    fn resolves_platform_config_paths_and_dorn_config_override() {
        let root = std::env::current_dir().unwrap();
        let xdg = root.join("xdg");
        let home = root.join("home");
        let appdata = root.join("appdata");
        let env = |key: &str| match key {
            "XDG_CONFIG_HOME" => Some(xdg.clone().into_os_string()),
            "HOME" => Some(home.clone().into_os_string()),
            "APPDATA" => Some(appdata.clone().into_os_string()),
            _ => None,
        };
        assert_eq!(
            config_path(&Os::Linux, env),
            Some((xdg.join("dorn").join("config.toml"), false))
        );
        assert_eq!(
            config_path(&Os::Macos, env),
            Some((
                home.join("Library")
                    .join("Application Support")
                    .join("dorn")
                    .join("config.toml"),
                false
            ))
        );
        assert_eq!(
            config_path(&Os::Windows, env),
            Some((appdata.join("dorn").join("config.toml"), false))
        );
        let override_path = root.join("custom.toml");
        assert_eq!(
            config_path(&Os::Linux, |k| {
                if k == "DORN_CONFIG" {
                    Some(override_path.clone().into_os_string())
                } else {
                    env(k)
                }
            }),
            Some((override_path, true))
        );
    }

    #[test]
    fn rejects_unknown_keys_such_as_solver_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "solver = \"pubgrub\"\n").unwrap();
        let err = load(&Os::Linux, |k| {
            (k == "DORN_CONFIG").then(|| path.clone().into_os_string())
        })
        .unwrap_err();
        assert!(matches!(err, Error::Config { .. }));
    }

    #[test]
    fn enforces_precedence_for_cache_offline_and_color() {
        let cfg = UserConfig {
            cache_dir: Some(PathBuf::from("/from-config")),
            offline: Some(true),
            color: Some(ColorChoice::Never),
        };
        let empty = |_: &str| None;

        // CLI wins over env and config.
        let (paths, source) =
            resolve_cache_paths(Some(Path::new("/from-cli")), &cfg, &Os::Linux, |k| {
                (k == "DORN_HOME").then(|| OsString::from("/from-env"))
            });
        assert_eq!(paths.unwrap().root, Path::new("/from-cli"));
        assert_eq!(source, ValueSource::Cli);

        // Env wins over config.
        let (paths, source) = resolve_cache_paths(None, &cfg, &Os::Linux, |k| {
            (k == "DORN_HOME").then(|| OsString::from("/from-env"))
        });
        assert_eq!(paths.unwrap().root, Path::new("/from-env"));
        assert_eq!(source, ValueSource::Env);

        // Config wins over default.
        let (paths, source) = resolve_cache_paths(None, &cfg, &Os::Linux, empty);
        assert_eq!(paths.unwrap().root, Path::new("/from-config"));
        assert_eq!(source, ValueSource::ConfigFile);

        // Offline precedence.
        assert_eq!(
            resolve_offline(false, &cfg, |k| (k == "DORN_OFFLINE").then(|| "0".into())).unwrap(),
            (false, ValueSource::Env)
        );
        assert_eq!(
            resolve_offline(false, &cfg, empty).unwrap(),
            (true, ValueSource::ConfigFile)
        );
        assert_eq!(
            resolve_offline(true, &cfg, empty).unwrap(),
            (true, ValueSource::Cli)
        );

        // Color precedence.
        assert_eq!(
            resolve_color(Some(ColorChoice::Always), &cfg, |k| {
                (k == "NO_COLOR").then(|| "1".into())
            }),
            (ColorChoice::Always, ValueSource::Cli)
        );
        assert_eq!(
            resolve_color(None, &UserConfig::default(), |k| {
                (k == "NO_COLOR").then(|| "1".into())
            }),
            (ColorChoice::Never, ValueSource::Env)
        );
        assert_eq!(
            resolve_color(None, &cfg, empty),
            (ColorChoice::Never, ValueSource::ConfigFile)
        );
    }
}
