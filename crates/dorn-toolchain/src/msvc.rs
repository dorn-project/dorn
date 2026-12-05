use std::{
    env::{JoinPathsError, join_paths},
    ffi::OsString,
    path::PathBuf,
};

use dorn_abi::CompilerFamily;
use dorn_core::{Target, Version};

use crate::{Error, ProbeEnv, Toolchain, ToolchainProbe};

const NAME: &str = "msvc (vswhere)";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MsvcEnvironment {
    pub include: Vec<PathBuf>,
    pub lib: Vec<PathBuf>,
    pub path: Vec<PathBuf>,
}

impl MsvcEnvironment {
    pub fn variables(&self) -> Result<[(&'static str, OsString); 3], JoinPathsError> {
        Ok([
            ("INCLUDE", join_paths(&self.include)?),
            ("LIB", join_paths(&self.lib)?),
            ("PATH", join_paths(&self.path)?),
        ])
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MsvcInstallation {
    pub toolchain: Toolchain,
    pub vc_tools_version: Version,
    pub windows_sdk_version: Option<String>,
    pub environment: MsvcEnvironment,
}

pub struct MsvcProbe;

impl ToolchainProbe for MsvcProbe {
    fn name(&self) -> &'static str {
        NAME
    }

    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        Ok(installations(env, &Target::host())?
            .into_iter()
            .map(|installation| installation.toolchain)
            .collect())
    }
}

#[cfg(windows)]
pub fn installations(env: &ProbeEnv, host: &Target) -> Result<Vec<MsvcInstallation>, Error> {
    discovery::discover(env, host, |exe, args| run(NAME, exe, args))
}

#[cfg(not(windows))]
pub fn installations(_env: &ProbeEnv, _host: &Target) -> Result<Vec<MsvcInstallation>, Error> {
    Ok(Vec::new())
}

pub fn msvc_build_env(env: ProbeEnv, toolchain: &Toolchain) -> Result<ProbeEnv, Error> {
    msvc_build_env_with_identity(env, toolchain).map(|(env, _)| env)
}

/// Pairs the build environment with the VC tools and SDK version identity used for caching.
pub fn msvc_build_env_with_identity(
    env: ProbeEnv,
    toolchain: &Toolchain,
) -> Result<(ProbeEnv, Option<String>), Error> {
    build_env(env, toolchain, |env| installations(env, &Target::host()))
}

fn build_env(
    mut env: ProbeEnv,
    toolchain: &Toolchain,
    installations: impl FnOnce(&ProbeEnv) -> Result<Vec<MsvcInstallation>, Error>,
) -> Result<(ProbeEnv, Option<String>), Error> {
    let family = toolchain.compiler.family;
    if !matches!(family, CompilerFamily::Msvc | CompilerFamily::ClangCl) {
        return Ok((env, None));
    }
    let installation = installations(&env)?
        .into_iter()
        .find(|item| {
            item.toolchain.target == toolchain.target
                && (family == CompilerFamily::ClangCl || item.toolchain.cc == toolchain.cc)
        })
        .ok_or_else(|| Error::Probe {
            probe: NAME,
            message: format!(
                "no matching build environment for {}",
                toolchain.cc.display()
            ),
        })?;
    env.vars
        .retain(|name, _| !name.eq_ignore_ascii_case("CL") && !name.eq_ignore_ascii_case("_CL_"));
    let vars = installation
        .environment
        .variables()
        .map_err(|error| Error::Probe {
            probe: NAME,
            message: error.to_string(),
        })?;
    for (key, value) in vars.into_iter().filter(|(key, _)| *key != "PATH") {
        let value = value.into_string().map_err(|_| Error::Probe {
            probe: NAME,
            message: format!("{key} contains non-Unicode paths"),
        })?;
        env.vars.retain(|name, _| !name.eq_ignore_ascii_case(key));
        env.vars.insert(key.into(), value);
    }
    if let Some(version) = &installation.windows_sdk_version {
        env.vars
            .retain(|name, _| !name.eq_ignore_ascii_case("WindowsSDKVersion"));
        env.vars.insert("WindowsSDKVersion".into(), version.clone());
        if let Some(root) = env
            .vars
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("WindowsSdkDir"))
            .map(|(_, root)| root.clone())
        {
            env.vars.insert("CMAKE_WINDOWS_KITS_10_DIR".into(), root);
        }
    }
    env.path_dirs.splice(..0, installation.environment.path);
    let identity = format!(
        "vc={};sdk={}",
        installation.vc_tools_version,
        installation
            .windows_sdk_version
            .as_deref()
            .unwrap_or("none"),
    );
    Ok((env, Some(identity)))
}

#[cfg(any(windows, test))]
pub(super) fn env_path(env: &ProbeEnv, name: &str) -> Option<PathBuf> {
    env.vars
        .iter()
        .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.is_empty())
        .map(|(_, value)| PathBuf::from(value))
}

#[cfg(windows)]
pub(super) fn run(
    probe: &'static str,
    exe: &std::path::Path,
    args: &[&str],
) -> Result<String, Error> {
    let mut command = std::process::Command::new(exe);
    if probe == NAME && exe.file_name().is_some_and(|name| name == "cl.exe") {
        command.env_remove("CL").env_remove("_CL_");
    }
    let output = command
        .args(args)
        .output()
        .map_err(|source| Error::ProbeCommand {
            program: exe.to_path_buf(),
            arg: args.join(" "),
            source,
        })?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(Error::Probe {
            probe,
            message: format!("{}: {}: {}", exe.display(), output.status, stderr.trim()),
        });
    }
    Ok(format!(
        "{}\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    ))
}

#[cfg(any(windows, test))]
mod discovery {
    use std::{cmp::Reverse, fs, path::Path};

    use dorn_abi::{CRuntime, CompilerId};
    use dorn_core::{Arch, Env, Os};

    use super::*;

    pub(super) fn discover(
        env: &ProbeEnv,
        host: &Target,
        run: impl Fn(&Path, &[&str]) -> Result<String, Error>,
    ) -> Result<Vec<MsvcInstallation>, Error> {
        let (host_dir, host_arch) = match host.arch {
            Arch::X86_64 => ("Hostx64", "x64"),
            Arch::Aarch64 => ("Hostarm64", "arm64"),
            _ => return Ok(Vec::new()),
        };
        let Some(program_files) = env_path(env, "ProgramFiles(x86)") else {
            return Ok(Vec::new());
        };
        let vswhere = program_files
            .join("Microsoft Visual Studio")
            .join("Installer")
            .join("vswhere.exe");
        if !vswhere.is_file() {
            return Ok(Vec::new());
        }
        let output = run(&vswhere, &["-products", "*", "-utf8", "-format", "text"])?;
        let Some((vc_tools_version, tools)) = installations_in(&output)
            .filter_map(|root| vc_tools(&root))
            .max_by(|(left_version, left_path), (right_version, right_path)| {
                (left_version, Reverse(left_path)).cmp(&(right_version, Reverse(right_path)))
            })
        else {
            return Ok(Vec::new());
        };
        // shortcut: no KitsRoot10 registry lookup, add it if non-default SDK installs need discovery.
        let sdk_root = env_path(env, "WindowsSdkDir")
            .unwrap_or_else(|| program_files.join("Windows Kits").join("10"));
        let host_bin = tools.join("bin").join(host_dir);

        let mut installations = Vec::new();
        for (target_dir, arch) in [("x64", Arch::X86_64), ("arm64", Arch::Aarch64)] {
            let bin = host_bin.join(target_dir);
            let cc = bin.join("cl.exe");
            if !cc.is_file() {
                continue;
            }
            let version = cl_version(&run(&cc, &[])?).ok_or_else(|| Error::Probe {
                probe: NAME,
                message: format!(
                    "{}: missing or invalid compiler version banner",
                    cc.display()
                ),
            })?;
            let windows_sdk_version = sdk_version(&sdk_root, target_dir);
            installations.push(MsvcInstallation {
                toolchain: Toolchain {
                    compiler: CompilerId {
                        family: CompilerFamily::Msvc,
                        version,
                    },
                    cxx: Some(cc.clone()),
                    cc,
                    linker: Some(bin.join("link.exe")),
                    archiver: Some(bin.join("lib.exe")),
                    target: Target {
                        arch,
                        os: Os::Windows,
                        env: Env::Msvc,
                    },
                    runtime: Some(CRuntime::Msvcrt {
                        static_link: false,
                        debug: false,
                    }),
                    cxx_stdlib: None,
                    apple_sdk: None,
                },
                vc_tools_version: vc_tools_version.clone(),
                environment: environment(
                    &tools,
                    &host_bin,
                    host_arch,
                    target_dir,
                    windows_sdk_version
                        .as_deref()
                        .map(|version| (sdk_root.as_path(), version)),
                ),
                windows_sdk_version,
            });
        }
        Ok(installations)
    }

    fn installations_in(output: &str) -> impl Iterator<Item = PathBuf> + '_ {
        output.lines().filter_map(|line| {
            line.trim_start_matches('\u{feff}')
                .strip_prefix("installationPath:")
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
        })
    }

    fn cl_version(output: &str) -> Option<Version> {
        output.split_whitespace().find_map(|token| {
            let version: Version = token.parse().ok()?;
            (version.pre.is_empty() && version.build.is_empty()).then_some(version)
        })
    }

    fn vc_tools(root: &Path) -> Option<(Version, PathBuf)> {
        let vc = root.join("VC");
        let tools = vc.join("Tools").join("MSVC");
        if let Ok(default) = fs::read_to_string(
            vc.join("Auxiliary")
                .join("Build")
                .join("Microsoft.VCToolsVersion.default.txt"),
        ) {
            let default = default.trim_start_matches('\u{feff}').trim();
            let path = tools.join(default);
            if let Ok(version) = default.parse() {
                if path.is_dir() {
                    return Some((version, path));
                }
            }
        }
        fs::read_dir(tools)
            .ok()?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let version = entry.file_name().to_str()?.parse::<Version>().ok()?;
                let path = entry.path();
                path.is_dir().then_some((version, path))
            })
            .max()
    }

    fn sdk_version(root: &Path, target: &str) -> Option<String> {
        fs::read_dir(root.join("Include"))
            .ok()?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let mut version = name.split('.').map(str::parse::<u32>);
                let key = [
                    version.next()?.ok()?,
                    version.next()?.ok()?,
                    version.next()?.ok()?,
                    version.next()?.ok()?,
                ];
                let lib = root.join("Lib").join(&name);
                (key[0] == 10
                    && version.next().is_none()
                    && entry.path().join("um").join("windows.h").is_file()
                    && lib.join("um").join(target).join("kernel32.lib").is_file()
                    && lib.join("ucrt").join(target).join("ucrt.lib").is_file())
                .then_some((key, name))
            })
            .max()
            .map(|(_, name)| name)
    }

    fn environment(
        tools: &Path,
        host_bin: &Path,
        host: &str,
        target: &str,
        sdk: Option<(&Path, &str)>,
    ) -> MsvcEnvironment {
        let mut include = vec![tools.join("include")];
        let atl = tools.join("ATLMFC").join("include");
        if atl.is_dir() {
            include.push(atl);
        }
        let mut lib = vec![tools.join("lib").join(target)];
        let atl = tools.join("ATLMFC").join("lib").join(target);
        if atl.is_dir() {
            lib.push(atl);
        }
        let mut path = vec![host_bin.join(target)];
        if host != target {
            path.push(host_bin.join(host));
        }
        if let Some((sdk, version)) = sdk {
            let sdk_include = sdk.join("Include").join(version);
            include.extend(
                ["ucrt", "shared", "um", "winrt", "cppwinrt"].map(|part| sdk_include.join(part)),
            );
            let sdk_lib = sdk.join("Lib").join(version);
            lib.extend(["ucrt", "um"].map(|part| sdk_lib.join(part).join(target)));
            path.push(sdk.join("bin").join(version).join(host));
        }
        MsvcEnvironment { include, lib, path }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::{fs, path::Path};

    use super::*;

    const BANNER: &str = "usage: cl [ option... ]\r\nMicrosoft (R) C/C++ Optimizing Compiler Version 19.44.35230 for x64\r\n";

    fn write(path: PathBuf, bytes: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn fixture(root: &Path) -> ProbeEnv {
        ProbeEnv {
            vars: [("PROGRAMFILES(X86)".into(), root.to_str().unwrap().into())].into(),
            ..ProbeEnv::default()
        }
    }

    fn vswhere(root: &Path) -> PathBuf {
        root.join("Microsoft Visual Studio")
            .join("Installer")
            .join("vswhere.exe")
    }

    #[test]
    fn selects_latest_vc_tools_and_derives_cross_environment() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let env = fixture(root);
        write(vswhere(root), "");

        let older = root.join("Older Install");
        fs::create_dir_all(older.join("VC/Tools/MSVC/14.9.30000")).unwrap();
        let tied = root.join("Z Tied Install");
        fs::create_dir_all(tied.join("VC/Tools/MSVC/14.44.35207")).unwrap();
        let selected = root.join("Selected Install");
        fs::create_dir_all(selected.join("VC/Tools/MSVC/14.50.0")).unwrap();
        write(
            selected.join("VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt"),
            "\u{feff}14.44.35207\r\n",
        );
        let tools = selected.join("VC/Tools/MSVC/14.44.35207");
        for target in ["x64", "arm64"] {
            write(tools.join("bin/Hostarm64").join(target).join("cl.exe"), "");
        }
        fs::create_dir_all(tools.join("ATLMFC/include")).unwrap();
        fs::create_dir_all(tools.join("ATLMFC/lib/x64")).unwrap();

        let sdk = root.join("Custom SDK");
        let mut env = env;
        env.vars
            .insert("windowssdkdir".into(), sdk.to_str().unwrap().into());
        for version in ["10.0.9999.0", "10.0.22621.0"] {
            write(sdk.join("Include").join(version).join("um/windows.h"), "");
            let lib = sdk.join("Lib").join(version);
            write(lib.join("um/x64/kernel32.lib"), "");
            write(lib.join("ucrt/x64/ucrt.lib"), "");
            write(lib.join("um/arm64/kernel32.lib"), "");
        }
        write(sdk.join("Lib/10.0.9999.0/ucrt/arm64/ucrt.lib"), "");
        fs::create_dir_all(sdk.join("Include/10.0.99999.0")).unwrap();
        let output = format!(
            "\u{feff}installationPath: {}\r\ninstallationPath: {}\r\ninstallationPath: {}\r\n",
            tied.display(),
            older.display(),
            selected.display()
        );
        let host = "aarch64-windows-msvc".parse().unwrap();
        let candidates = discovery::discover(&env, &host, |exe, args| {
            if exe == vswhere(root) {
                assert_eq!(args, ["-products", "*", "-utf8", "-format", "text"]);
                Ok(output.clone())
            } else {
                assert!(args.is_empty());
                Ok(BANNER.into())
            }
        })
        .unwrap();
        assert_eq!(candidates.len(), 2);
        let x64 = &candidates[0];
        let x64_bin = tools.join("bin/Hostarm64/x64");
        assert_eq!(x64.toolchain.cc, x64_bin.join("cl.exe"));
        assert_eq!(x64.toolchain.linker, Some(x64_bin.join("link.exe")));
        assert_eq!(x64.toolchain.archiver, Some(x64_bin.join("lib.exe")));
        assert_eq!(x64.toolchain.target.to_string(), "x86_64-windows-msvc");
        assert_eq!(x64.vc_tools_version, Version::new(14, 44, 35207));
        assert_eq!(x64.windows_sdk_version.as_deref(), Some("10.0.22621.0"));
        assert_eq!(x64.toolchain.compiler.version, Version::new(19, 44, 35230));
        assert_eq!(
            x64.toolchain
                .abi_profile("release", None)
                .unwrap()
                .c_runtime,
            dorn_abi::CRuntime::Msvcrt {
                static_link: false,
                debug: false,
            }
        );
        assert_eq!(
            x64.environment.path,
            [
                x64_bin,
                tools.join("bin/Hostarm64/arm64"),
                sdk.join("bin/10.0.22621.0/arm64"),
            ]
        );
        assert_eq!(
            x64.environment.lib,
            [
                tools.join("lib/x64"),
                tools.join("ATLMFC/lib/x64"),
                sdk.join("Lib/10.0.22621.0/ucrt/x64"),
                sdk.join("Lib/10.0.22621.0/um/x64"),
            ]
        );
        assert_eq!(
            x64.environment.include,
            [tools.join("include"), tools.join("ATLMFC/include")]
                .into_iter()
                .chain(
                    ["ucrt", "shared", "um", "winrt", "cppwinrt"]
                        .map(|part| sdk.join("Include/10.0.22621.0").join(part))
                )
                .collect::<Vec<_>>()
        );
        let arm64 = &candidates[1];
        assert_eq!(arm64.toolchain.target, host);
        assert_eq!(arm64.windows_sdk_version.as_deref(), Some("10.0.9999.0"));
        assert_eq!(
            arm64.environment.path,
            [
                tools.join("bin/Hostarm64/arm64"),
                sdk.join("bin/10.0.9999.0/arm64"),
            ]
        );
        assert_eq!(
            arm64.environment.lib,
            [
                tools.join("lib/arm64"),
                sdk.join("Lib/10.0.9999.0/ucrt/arm64"),
                sdk.join("Lib/10.0.9999.0/um/arm64"),
            ]
        );
        let [include, lib, path] = arm64.environment.variables().unwrap();
        for ((name, value), expected) in [
            (include, ("INCLUDE", &arm64.environment.include)),
            (lib, ("LIB", &arm64.environment.lib)),
            (path, ("PATH", &arm64.environment.path)),
        ] {
            assert_eq!(name, expected.0);
            assert!(std::env::split_paths(&value).eq(expected.1.iter().cloned()));
        }
    }

    #[test]
    fn overlays_only_the_matching_msvc_environment() {
        let target = "aarch64-windows-msvc".parse().unwrap();
        let mut toolchain = Toolchain {
            compiler: dorn_abi::CompilerId {
                family: CompilerFamily::Msvc,
                version: Version::new(19, 40, 0),
            },
            cc: "cl.exe".into(),
            cxx: None,
            linker: None,
            archiver: None,
            target,
            runtime: None,
            cxx_stdlib: None,
            apple_sdk: None,
        };
        let mut installation = MsvcInstallation {
            toolchain: toolchain.clone(),
            vc_tools_version: Version::new(14, 40, 0),
            windows_sdk_version: Some("10.0.22621.0".into()),
            environment: MsvcEnvironment {
                include: vec!["vc/include".into()],
                lib: vec!["vc/lib".into()],
                path: vec!["vc/bin".into()],
            },
        };
        let env = ProbeEnv {
            vars: [
                ("Include".into(), "old".into()),
                ("lib".into(), "old".into()),
                ("windowssdkversion".into(), "old".into()),
                ("WindowsSdkDir".into(), "sdk root".into()),
                ("cL".into(), "/MT".into()),
                ("_cl_".into(), "/DTEST".into()),
            ]
            .into(),
            path_dirs: vec!["original".into()],
        };
        let (matched, identity) =
            build_env(env.clone(), &toolchain, |_| Ok(vec![installation.clone()])).unwrap();
        assert_eq!(identity.as_deref(), Some("vc=14.40.0;sdk=10.0.22621.0"));
        assert_eq!(matched.vars.len(), 5);
        assert_eq!(matched.vars["INCLUDE"], "vc/include");
        assert_eq!(matched.vars["LIB"], "vc/lib");
        assert_eq!(matched.vars["WindowsSDKVersion"], "10.0.22621.0");
        assert_eq!(matched.vars["CMAKE_WINDOWS_KITS_10_DIR"], "sdk root");
        assert!(matched.vars.keys().all(|name| {
            !name.eq_ignore_ascii_case("CL") && !name.eq_ignore_ascii_case("_CL_")
        }));
        assert_eq!(
            matched.path_dirs,
            [PathBuf::from("vc/bin"), PathBuf::from("original")]
        );
        installation.toolchain.cc = "other/cl.exe".into();
        assert!(build_env(env.clone(), &toolchain, |_| Ok(vec![installation.clone()])).is_err());
        toolchain.compiler.family = CompilerFamily::ClangCl;
        installation.windows_sdk_version = None;
        let (matched, identity) =
            build_env(env.clone(), &toolchain, |_| Ok(vec![installation.clone()])).unwrap();
        assert_eq!(identity.as_deref(), Some("vc=14.40.0;sdk=none"));
        assert!(!matched.vars.contains_key("cL"));
        assert!(!matched.vars.contains_key("_cl_"));
        installation.toolchain.target = "x86_64-windows-msvc".parse().unwrap();
        assert!(build_env(env.clone(), &toolchain, |_| Ok(vec![installation])).is_err());
        toolchain.compiler.family = CompilerFamily::Clang;
        assert_eq!(
            build_env(env.clone(), &toolchain, |_| unreachable!())
                .unwrap()
                .0
                .vars,
            env.vars
        );
    }

    #[test]
    fn handles_missing_tools_and_garbage_banner() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let env = fixture(root);
        let host = "x86_64-windows-msvc".parse().unwrap();
        for env in [&ProbeEnv::default(), &env] {
            assert!(
                discovery::discover(env, &host, |_, _| unreachable!())
                    .unwrap()
                    .is_empty()
            );
        }
        write(vswhere(root), "");
        assert!(
            discovery::discover(&env, &host, |_, _| Ok(String::new()))
                .unwrap()
                .is_empty()
        );
        let tools = root.join("VC/Tools/MSVC/14.44.35207");
        fs::create_dir_all(root.join("VC/Tools/MSVC/14.9.0")).unwrap();
        write(tools.join("bin/Hostx64/x64/cl.exe"), "");
        let probe = |banner: &str| {
            discovery::discover(&env, &host, |exe, _| {
                Ok(if exe == vswhere(root) {
                    format!("installationPath: {}", root.display())
                } else {
                    banner.into()
                })
            })
        };
        let candidates = probe(BANNER).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].environment.include, [tools.join("include")]);
        assert_eq!(candidates[0].environment.lib, [tools.join("lib/x64")]);
        assert_eq!(
            candidates[0].environment.path,
            [tools.join("bin/Hostx64/x64")]
        );
        assert!(matches!(
            probe("garbage banner"),
            Err(Error::Probe { probe: NAME, .. })
        ));
        for banner in [
            "Microsoft (R) C/C++-Optimierungscompiler Version 19.44.35230 für x64",
            "Microsoft (R) C/C++ Optimizing Compiler バージョン 19.44.35230 (x64)",
        ] {
            let candidates = probe(banner).unwrap();
            assert_eq!(
                candidates[0].toolchain.compiler.version,
                Version::new(19, 44, 35230)
            );
        }
        assert!(matches!(
            probe("Copyright (C) Microsoft Corporation. All rights reserved.\nCopyright 1985-2026"),
            Err(Error::Probe { probe: NAME, .. })
        ));
    }

    #[cfg(windows)]
    pub(crate) fn compile_hello(compiler: &Toolchain, env: &MsvcEnvironment, object_only: bool) {
        use std::process::Command;

        use dorn_abi::CompilerFamily;
        use dorn_core::Arch;

        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path().join("hello.c"),
            "#include <stdio.h>\nint main(void) { puts(\"hello\"); return 0; }\n",
        );
        let bare_cl = object_only && compiler.compiler.family == CompilerFamily::Msvc;
        let program = if bare_cl {
            Path::new("cl.exe")
        } else {
            &compiler.cc
        };
        let mut command = Command::new(program);
        command
            .current_dir(dir.path())
            .env_clear()
            .envs(env.variables().unwrap());
        for key in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.args(["/nologo", "hello.c"]);
        if object_only {
            command.arg("/c");
        } else {
            command.arg("/Fehello.exe");
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}: {}\n{}",
            compiler.cc.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        if object_only {
            let object = fs::read(dir.path().join("hello.obj")).unwrap();
            if bare_cl {
                let machine: u16 = match compiler.target.arch {
                    Arch::X86_64 => 0x8664,
                    Arch::Aarch64 => 0xaa64,
                    _ => unreachable!(),
                };
                assert_eq!(object.get(..2), Some(machine.to_le_bytes().as_slice()));
                println!("cl.exe via derived PATH emitted COFF machine {machine:#06x}");
            }
        } else {
            let output = Command::new(dir.path().join("hello.exe")).output().unwrap();
            assert!(output.status.success());
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
        }
        println!(
            "{} ({}) {} hello.c",
            compiler.cc.display(),
            compiler.target,
            if object_only {
                "compiled"
            } else {
                "compiled, linked and ran"
            },
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_msvc_compiles_and_links_outside_developer_prompt() {
        let env = ProbeEnv::from_process();
        let host = Target::host();
        let candidates = installations(&env, &host).unwrap();
        let probe = MsvcProbe.probe(&env).unwrap();
        if !env_path(&env, "ProgramFiles(x86)").is_some_and(|root| vswhere(&root).is_file()) {
            assert!(probe.is_empty() && candidates.is_empty());
            return;
        }
        assert_eq!(
            probe.iter().collect::<Vec<_>>(),
            candidates
                .iter()
                .map(|candidate| &candidate.toolchain)
                .collect::<Vec<_>>()
        );
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.toolchain.target.arch == host.arch)
        );
        for candidate in candidates {
            let toolchain = &candidate.toolchain;
            assert!(toolchain.cc.is_file());
            for tool in [&toolchain.cxx, &toolchain.linker, &toolchain.archiver] {
                assert!(tool.as_ref().unwrap().is_file());
            }
            compile_hello(
                toolchain,
                &candidate.environment,
                toolchain.target.arch != host.arch,
            );
        }
    }
}
