use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use dorn_core::Os;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CachePaths {
    pub root: PathBuf,
    pub cas: PathBuf,
    pub binary_cache: PathBuf,
    pub build: PathBuf,
    pub staging: PathBuf,
}

impl CachePaths {
    pub fn resolve(
        override_dir: Option<&Path>,
        os: &Os,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Option<Self> {
        let read = |name: &str| {
            var(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let root = if let Some(path) = override_dir {
            path.to_path_buf()
        } else if let Some(path) = read("DORN_HOME") {
            path
        } else {
            let base = match os {
                Os::Linux => read("XDG_CACHE_HOME")
                    .filter(|path| path.is_absolute())
                    .or_else(|| read("HOME").map(|home| home.join(".cache"))),
                Os::Macos => read("HOME").map(|home| home.join("Library").join("Caches")),
                Os::Windows => read("LOCALAPPDATA"),
                Os::Other(_) => None,
            }?;
            base.join("dorn")
        };
        Some(Self {
            cas: root.join("cas"),
            binary_cache: root.join("binary-cache"),
            build: root.join("build"),
            staging: root.join("staging"),
            root,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_platform_roots_and_layout() {
        let absolute = std::env::current_dir().unwrap();
        let xdg = absolute.join("xdg");
        let home = absolute.join("home");
        let appdata = absolute.join("local");
        let var = |key: &str| match key {
            "HOME" => Some(home.clone().into_os_string()),
            "XDG_CACHE_HOME" => Some(xdg.clone().into_os_string()),
            "LOCALAPPDATA" => Some(appdata.clone().into_os_string()),
            _ => None,
        };
        let linux = CachePaths::resolve(None, &Os::Linux, var).unwrap();
        assert_eq!(linux.root, xdg.join("dorn"));
        assert_eq!(linux.cas, linux.root.join("cas"));
        assert_eq!(linux.binary_cache, linux.root.join("binary-cache"));
        assert_eq!(linux.build, linux.root.join("build"));
        assert_eq!(linux.staging, linux.root.join("staging"));
        assert_eq!(
            CachePaths::resolve(None, &Os::Linux, |key| {
                if key == "XDG_CACHE_HOME" {
                    Some("relative-ignored".into())
                } else {
                    var(key)
                }
            })
            .unwrap()
            .root,
            home.join(".cache").join("dorn")
        );
        assert_eq!(
            CachePaths::resolve(None, &Os::Macos, var).unwrap().root,
            home.join("Library").join("Caches").join("dorn")
        );
        assert_eq!(
            CachePaths::resolve(None, &Os::Windows, var).unwrap().root,
            appdata.join("dorn")
        );
    }

    #[test]
    fn prioritizes_cli_and_environment_over_the_platform_default() {
        let var = |key: &str| (key == "DORN_HOME").then(|| "custom home".into());
        let cli = Path::new("custom flag");
        assert_eq!(
            CachePaths::resolve(Some(cli), &Os::Linux, var)
                .unwrap()
                .root,
            cli
        );
        assert_eq!(
            CachePaths::resolve(None, &Os::Linux, var).unwrap().root,
            Path::new("custom home")
        );
        assert!(CachePaths::resolve(None, &Os::Macos, |_| None).is_none());
        assert!(CachePaths::resolve(None, &Os::Windows, |_| Some(OsString::new())).is_none());
    }
}
