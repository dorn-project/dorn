use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use boba_abi::{CRuntime, CompilerFamily};
use boba_core::{Arch, Env, Os, Target, Version};

use crate::{BuildBackend, BuildContext, Error, cmake::run_program};

const MSBUILD_EXE: &str = "MSBuild.exe";

pub struct MsBuildBackend;

impl MsBuildBackend {
    pub fn supports_target(target: &Target) -> bool {
        target_platform(target).is_some()
    }
}

impl BuildBackend for MsBuildBackend {
    fn name(&self) -> &'static str {
        "msbuild"
    }

    fn validate_target(&self, host: &Target, target: &Target) -> Result<(), Error> {
        if host.os == Os::Windows && Self::supports_target(target) {
            Ok(())
        } else {
            Err(Error::UnsupportedPlatform("MSBuild"))
        }
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        platform(ctx)?;
        project(ctx)?;
        staging(ctx)?;
        // Stop implicit MSBuild and NuGet searches at the staged source root.
        for name in [
            "Directory.Build.props",
            "Directory.Build.targets",
            "Directory.Packages.props",
        ] {
            match File::create_new(ctx.source_dir.join(name)) {
                Ok(mut file) => file.write_all(
                    br#"<Project xmlns="http://schemas.microsoft.com/developer/msbuild/2003" />"#,
                )?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        fs::create_dir_all(ctx.build_dir.join("out"))?;
        Ok(())
    }

    fn build(&self, ctx: &BuildContext) -> Result<(), Error> {
        let args = build_args(ctx)?;
        let runtime = match ctx.abi.c_runtime {
            CRuntime::Msvcrt {
                static_link: false,
                debug: false,
            } => "/MD",
            CRuntime::Msvcrt {
                static_link: false,
                debug: true,
            } => "/MDd",
            CRuntime::Msvcrt {
                static_link: true,
                debug: false,
            } => "/MT",
            CRuntime::Msvcrt {
                static_link: true,
                debug: true,
            } => "/MTd",
            _ => {
                return Err(Error::UnsupportedPlatform(
                    "MSBuild without an MSVC runtime",
                ));
            }
        };
        let executable = installed_msbuild(&ctx.toolchain.cc)
            .or_else(|| ctx.env.find_program(Path::new(MSBUILD_EXE)))
            .ok_or(Error::ProgramNotFound(MSBUILD_EXE))?;
        run_program(ctx, &executable, MSBUILD_EXE, "build", args, |cmd| {
            cmd.current_dir(&ctx.source_dir).env("_CL_", runtime);
            if !ctx.dependency_prefixes.is_empty() {
                for (variable, directory) in [("BobaInclude", "include"), ("BobaLib", "lib")] {
                    let paths = ctx
                        .dependency_prefixes
                        .iter()
                        .map(|prefix| prefix.join(directory));
                    cmd.env(
                        variable,
                        std::env::join_paths(paths).map_err(io::Error::other)?,
                    );
                }
            }
            Ok(())
        })
    }

    fn install(&self, ctx: &BuildContext) -> Result<(), Error> {
        platform(ctx)?;
        let out = ctx.build_dir.join("out");
        let files = staging(ctx)?
            .into_iter()
            .map(|(option, destination, source, header)| {
                let root = if header { &ctx.source_dir } else { &out };
                let file = input_file(option, root, source)?;
                if !header {
                    validate_machine(&file, source, destination, &ctx.toolchain.target.arch)
                        .map_err(|err| invalid(option, err))?;
                }
                Ok((file, ctx.install_dir.join(destination)))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for (source, destination) in files {
            if let Some(dir) = destination.parent() {
                fs::create_dir_all(dir)?;
            }
            let mut file = File::create_new(destination)?;
            io::copy(&mut File::open(source)?, &mut file)?;
        }
        Ok(())
    }
}

fn invalid(option: &str, reason: impl ToString) -> Error {
    Error::ConfigureOption {
        option: option.into(),
        reason: reason.to_string(),
    }
}

fn platform(ctx: &BuildContext) -> Result<&'static str, Error> {
    target_platform(&ctx.toolchain.target)
        .filter(|_| {
            cfg!(windows)
                && ctx.host.os == Os::Windows
                && ctx.toolchain.compiler.family == CompilerFamily::Msvc
        })
        .ok_or(Error::UnsupportedPlatform(
            "MSBuild with the selected MSVC toolchain",
        ))
}

fn target_platform(target: &Target) -> Option<&'static str> {
    match target {
        Target {
            os: Os::Windows,
            env: Env::Msvc,
            arch: Arch::X86_64,
        } => Some("x64"),
        Target {
            os: Os::Windows,
            env: Env::Msvc,
            arch: Arch::Aarch64,
        } => Some("ARM64"),
        _ => None,
    }
}

fn vc_tools(cc: &Path) -> Option<&Path> {
    let tools = cc.ancestors().nth(4)?;
    let vc = tools.ancestors().nth(3)?;
    (vc.file_name() == Some(OsStr::new("VC"))).then_some(tools)
}

fn installed_msbuild(cc: &Path) -> Option<PathBuf> {
    let root = vc_tools(cc)?.ancestors().nth(4)?.join("MSBuild");
    ["Current", "15.0"]
        .into_iter()
        .map(|version| root.join(version).join("Bin").join(MSBUILD_EXE))
        .find(|path| path.is_file())
}

fn msvc_platform_toolset(version: &Version) -> Option<&'static str> {
    match (version.major, version.minor) {
        (19, 0..=9) => Some("v140"),
        (19, 10..=19) => Some("v141"),
        (19, 20..=29) => Some("v142"),
        (19, 30..=49) => Some("v143"),
        (19, 50..=59) => Some("v145"),
        _ => None,
    }
}

fn build_args(ctx: &BuildContext) -> Result<Vec<OsString>, Error> {
    let platform = platform(ctx)?;
    let version = &ctx.toolchain.compiler.version;
    let toolset = msvc_platform_toolset(version)
        .ok_or_else(|| invalid("msbuild", format!("no platform toolset for MSVC {version}")))?;
    let config = if ctx.profile.eq_ignore_ascii_case("debug") {
        "Debug"
    } else {
        "Release"
    };
    let output = std::path::absolute(ctx.build_dir.join("out"))?;
    let out = path_property(&output)?;
    let mut args = vec![
        project(ctx)?.into_os_string(),
        "/nologo".into(),
        "/t:Build".into(),
        "/noAutoResponse".into(),
        "/nr:false".into(),
        format!("/m:{}", ctx.jobs.max(1)).into(),
        format!("/p:Configuration={config}").into(),
        format!("/p:Platform={platform}").into(),
        format!("/p:PlatformToolset={toolset}").into(),
        format!("/p:OutDir={out}\\").into(),
    ];
    if !ctx.dependency_prefixes.is_empty() {
        let extensions = std::path::absolute(ctx.build_dir.join("msbuild-user-extensions"))?;
        for version in ["Current", "15.0"] {
            let imports = extensions
                .join(version)
                .join("Imports/Microsoft.Common.props/ImportAfter");
            fs::create_dir_all(&imports)?;
            fs::write(
                imports.join("boba-dependency-paths.targets"),
                r#"<Project xmlns="http://schemas.microsoft.com/developer/msbuild/2003">
  <Target Name="BobaDependencyPaths" BeforeTargets="SetBuildDefaultEnvironmentVariables">
    <PropertyGroup>
      <IncludePath>$(BobaInclude);$(IncludePath)</IncludePath>
      <LibraryPath>$(BobaLib);$(LibraryPath)</LibraryPath>
    </PropertyGroup>
  </Target>
</Project>"#,
            )?;
        }
        args.push(
            format!(
                "/p:MSBuildUserExtensionsPath={}",
                path_property(&extensions)?
            )
            .into(),
        );
    }
    if let Some(version) = vc_tools(&ctx.toolchain.cc)
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
    {
        args.push(format!("/p:VCToolsVersion={version}").into());
    }
    if let Some((_, version)) = ctx
        .env
        .vars
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("WindowsSDKVersion"))
    {
        args.push(
            format!(
                "/p:WindowsTargetPlatformVersion={}",
                version.trim_end_matches(['/', '\\'])
            )
            .into(),
        );
    }
    Ok(args)
}

fn path_property(path: &Path) -> Result<String, Error> {
    Ok(path
        .to_str()
        .ok_or_else(|| invalid("msbuild", "property path must be Unicode"))?
        .replace('%', "%25")
        .replace(';', "%3B")
        .replace(',', "%2C"))
}

fn project(ctx: &BuildContext) -> Result<PathBuf, Error> {
    const OPTION: &str = "msbuild.project";
    let path = ctx
        .options
        .get(OPTION)
        .ok_or_else(|| invalid(OPTION, "expected a project or solution path"))?;
    if !Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vcxproj") || ext.eq_ignore_ascii_case("sln"))
    {
        return Err(invalid(OPTION, "expected a .vcxproj or .sln path"));
    }
    input_file(OPTION, &ctx.source_dir, path)?;
    Ok(std::path::absolute(ctx.source_dir.join(path))?)
}

fn input_file(option: &str, root: &Path, relative: &str) -> Result<PathBuf, Error> {
    boba_cache::validate_path(relative).map_err(|err| invalid(option, err))?;
    let root = root.canonicalize()?;
    let path = root.join(relative);
    let resolved = path
        .canonicalize()
        .map_err(|err| invalid(option, format!("{}: {err}", path.display())))?;
    if !resolved.starts_with(&root) || !resolved.is_file() {
        return Err(invalid(
            option,
            "expected a regular file inside its staging root",
        ));
    }
    Ok(resolved)
}

fn validate_machine(file: &Path, source: &str, destination: &str, arch: &Arch) -> io::Result<()> {
    let mut archive = None;
    for path in [destination, source] {
        if let Some(ext) = Path::new(path).extension() {
            if ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("exe") {
                archive = Some(false);
                break;
            }
            if ext.eq_ignore_ascii_case("lib") {
                archive = Some(true);
                break;
            }
        }
    }
    let Some(archive) = archive else {
        return Ok(());
    };
    let expected = match arch {
        Arch::X86_64 => 0x8664,
        Arch::Aarch64 => 0xaa64,
        _ => return Err(bad_artifact("unsupported artifact architecture")),
    };
    let input = File::open(file)?;
    let len = input.metadata()?.len();
    let mut input = BufReader::new(input);
    if archive {
        check_archive_machine(&mut input, len, expected)
    } else {
        check_machine(pe_machine(&mut input)?, expected)
    }
}

fn bad_artifact(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.into())
}

fn check_machine(machine: u16, expected: u16) -> io::Result<()> {
    if machine != expected {
        return Err(bad_artifact(format!(
            "wrong artifact machine {machine:#06x}; expected {expected:#06x}"
        )));
    }
    Ok(())
}

fn pe_machine(input: &mut (impl Read + Seek)) -> io::Result<u16> {
    let mut dos = [0; 64];
    input.read_exact(&mut dos)?;
    if !dos.starts_with(b"MZ") {
        return Err(bad_artifact("expected a PE image"));
    }
    let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    input.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut header = [0; 24];
    input.read_exact(&mut header)?;
    if !header.starts_with(b"PE\0\0") {
        return Err(bad_artifact("invalid PE signature"));
    }
    Ok(u16::from_le_bytes([header[4], header[5]]))
}

fn check_archive_machine(
    input: &mut (impl Read + Seek),
    len: u64,
    expected: u16,
) -> io::Result<()> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    if &magic != b"!<arch>\n" {
        return Err(bad_artifact("expected a COFF library archive"));
    }
    let mut offset = 8;
    let mut found = false;
    while offset < len {
        let mut header = [0; 60];
        input.read_exact(&mut header)?;
        if !header.ends_with(b"`\n") {
            return Err(bad_artifact("invalid COFF archive member header"));
        }
        let size = std::str::from_utf8(&header[48..58])
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .ok_or_else(|| bad_artifact("invalid COFF archive member size"))?;
        offset = offset
            .checked_add(60)
            .and_then(|start| start.checked_add(size))
            .and_then(|end| end.checked_add(size % 2))
            .filter(|end| *end <= len)
            .ok_or_else(|| bad_artifact("truncated COFF archive member"))?;
        let name = header[..16].trim_ascii_end();
        if !matches!(name, b"/" | b"//" | b"/SYM64/") {
            if size < 20 {
                return Err(bad_artifact("truncated COFF object header"));
            }
            let mut object = [0; 20];
            input.read_exact(&mut object)?;
            let machine = if object.starts_with(&[0, 0, 0xff, 0xff]) {
                u16::from_le_bytes([object[6], object[7]])
            } else {
                u16::from_le_bytes([object[0], object[1]])
            };
            check_machine(machine, expected)?;
            found = true;
        }
        input.seek(SeekFrom::Start(offset))?;
    }
    if !found {
        return Err(bad_artifact("COFF archive contains no objects"));
    }
    Ok(())
}

type StagedFile<'a> = (&'a str, &'a str, &'a str, bool);

fn staging(ctx: &BuildContext) -> Result<Vec<StagedFile<'_>>, Error> {
    let mut files = Vec::new();
    let mut destinations = std::collections::BTreeSet::new();
    for (option, source) in &ctx.options {
        let (destination, header) = if let Some(path) = option.strip_prefix("msbuild.artifact.") {
            (path, false)
        } else if let Some(path) = option.strip_prefix("msbuild.header.") {
            (path, true)
        } else {
            continue;
        };
        boba_cache::validate_path(source).map_err(|err| invalid(option, err))?;
        boba_cache::validate_path(destination).map_err(|err| invalid(option, err))?;
        let top = destination.split_once('/').map(|(top, _)| top);
        if !matches!(
            (header, top),
            (true, Some("include")) | (false, Some("lib" | "bin"))
        ) {
            return Err(invalid(
                option,
                "stage headers under include/ and artifacts under bin/ or lib/",
            ));
        }
        let (from, to) = (Path::new(source), Path::new(destination));
        if !header
            && [from, to].iter().any(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
            })
        {
            if from.file_name() != to.file_name() {
                return Err(invalid(
                    option,
                    format!("cannot rename a DLL from {source} to {destination}"),
                ));
            }
            if to.parent() != Some(Path::new("bin")) {
                return Err(invalid(option, "DLLs must be staged directly under bin/"));
            }
        }
        if !destinations.insert(destination.to_lowercase()) {
            return Err(invalid(option, "duplicate destination"));
        }
        files.push((option.as_str(), destination, source.as_str(), header));
    }
    if files.is_empty() {
        return Err(invalid(
            "msbuild",
            "declare at least one artifact or header to install",
        ));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmake::tests::context;

    #[test]
    fn prefers_current_msbuild_with_a_vs_2017_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cc = root.join("VC/Tools/MSVC/14.16.27023/bin/Hostx64/x64/cl.exe");
        assert_eq!(installed_msbuild(&cc), None);
        for version in ["15.0", "Current"] {
            let bin = root.join("MSBuild").join(version).join("Bin");
            fs::create_dir_all(&bin).unwrap();
            let msbuild = bin.join(MSBUILD_EXE);
            File::create(&msbuild).unwrap();
            assert_eq!(installed_msbuild(&cc), Some(msbuild));
        }
    }

    #[test]
    fn maps_msvc_versions_to_platform_toolsets() {
        for (minor, toolset) in [
            (0, "v140"),
            (16, "v141"),
            (29, "v142"),
            (30, "v143"),
            (44, "v143"),
            (50, "v145"),
        ] {
            assert_eq!(
                msvc_platform_toolset(&Version::new(19, minor, 0)),
                Some(toolset)
            );
        }
        assert_eq!(msvc_platform_toolset(&Version::new(20, 0, 0)), None);
    }

    #[test]
    fn checks_every_coff_archive_member() {
        let mut archive = b"!<arch>\n".to_vec();
        let mut regular = [0; 20];
        regular[..2].copy_from_slice(&0x8664u16.to_le_bytes());
        let mut import = [0; 20];
        import[..4].copy_from_slice(&[0, 0, 0xff, 0xff]);
        import[6..8].copy_from_slice(&0xaa64u16.to_le_bytes());
        for (name, data) in [("/", &b"x"[..]), ("plain.obj/", &regular), ("/0", &import)] {
            let header = format!("{name:<16}{:<32}{:<10}`\n", "", data.len());
            archive.extend_from_slice(header.as_bytes());
            archive.extend_from_slice(data);
            if data.len() % 2 != 0 {
                archive.push(b'\n');
            }
        }
        let len = archive.len() as u64;
        let check = |bytes: &[u8]| {
            check_archive_machine(&mut io::Cursor::new(bytes), bytes.len() as u64, 0x8664)
        };
        assert!(check(&archive).unwrap_err().to_string().contains("0xaa64"));
        let start = (len as usize) - import.len();
        archive[start + 6..start + 8].copy_from_slice(&0x8664u16.to_le_bytes());
        assert!(check(&archive).is_ok());
        assert!(check(&archive[..archive.len() - 1]).is_err());
    }

    #[test]
    fn maps_only_supported_windows_targets() {
        for (triple, platform) in [
            ("x86_64-windows-msvc", Some("x64")),
            ("aarch64-windows-msvc", Some("ARM64")),
            ("x86_64-windows-gnu", None),
            ("x86_64-linux-gnu", None),
        ] {
            assert_eq!(target_platform(&triple.parse().unwrap()), platform);
        }
    }

    #[test]
    fn executor_target_validation_allows_msbuild_cross_architecture() {
        let host = "x86_64-windows-msvc".parse().unwrap();
        let target = "aarch64-windows-msvc".parse().unwrap();
        assert!(MsBuildBackend.validate_target(&host, &target).is_ok());
        assert!(crate::CMakeBackend.validate_target(&host, &target).is_err());
        let linux = "x86_64-linux-gnu".parse().unwrap();
        assert!(MsBuildBackend.validate_target(&linux, &target).is_err());
        assert!(MsBuildBackend.validate_target(&host, &linux).is_err());
    }

    #[test]
    fn rejects_missing_or_invalid_staging_rules() {
        let mut ctx = context(Path::new("unused"));
        assert!(staging(&ctx).is_err());
        for (key, value) in [
            ("msbuild.header.include/test.h", "../test.h"),
            ("msbuild.artifact.include/test.h", "test.h"),
            ("msbuild.artifact.lib/../test.lib", "test.lib"),
        ] {
            ctx.options.insert(key.into(), value.into());
            assert!(staging(&ctx).is_err(), "{key}");
            ctx.options.remove(key);
        }
        ctx.options
            .insert("msbuild.header.include/test.h".into(), "test.h".into());
        ctx.options
            .insert("msbuild.header.include/TEST.H".into(), "test.h".into());
        assert!(staging(&ctx).is_err());
    }

    #[test]
    fn dll_staging_preserves_the_file_name() {
        let mut ctx = context(Path::new("unused"));
        for (destination, source) in [
            ("bin/renamed.dll", "build/test.dll"),
            ("bin/test.dat", "build/test.DLL"),
            ("bin/test.dll", "build/test.dat"),
        ] {
            let option = format!("msbuild.artifact.{destination}");
            ctx.options.insert(option.clone(), source.into());
            let error = staging(&ctx).unwrap_err().to_string();
            assert!(error.contains("cannot rename a DLL"), "{error}");
            ctx.options.remove(&option);
        }
        ctx.options.insert(
            "msbuild.artifact.bin/test.dll".into(),
            "build/test.dll".into(),
        );
        assert!(staging(&ctx).is_ok());
    }

    #[test]
    fn dll_staging_requires_the_bin_root() {
        let mut ctx = context(Path::new("unused"));
        for destination in ["bin/drivers/test.DLL", "lib/test.DLL"] {
            let option = format!("msbuild.artifact.{destination}");
            ctx.options.insert(option.clone(), "build/test.DLL".into());
            let error = staging(&ctx).unwrap_err().to_string();
            assert!(
                error.contains("DLLs must be staged directly under bin/"),
                "{error}"
            );
            ctx.options.remove(&option);
        }
    }

    #[cfg(windows)]
    #[test]
    fn builds_and_stages_native_and_cross_dlls() {
        use boba_toolchain::{MsvcProbe, ProbeEnv, ToolchainProbe, msvc_build_env};

        let host = Target::host();
        let env = ProbeEnv::from_process();
        let candidates = MsvcProbe.probe(&env).unwrap();
        for (arch, machine) in [(Arch::X86_64, 0x8664u16), (Arch::Aarch64, 0xaa64)] {
            let Some(toolchain) = candidates.iter().find(|tools| tools.target.arch == arch) else {
                eprintln!("skipping MSBuild {:?}: MSVC tools unavailable", arch);
                continue;
            };
            let temp = tempfile::tempdir().unwrap();
            let mut ctx = context(temp.path());
            ctx.build_dir = temp.path().join("build with spaces");
            ctx.host = host.clone();
            ctx.toolchain = toolchain.clone();
            ctx.abi = toolchain.abi_profile(&ctx.profile, None).unwrap();
            ctx.env = msvc_build_env(env.clone(), toolchain).unwrap();
            ctx.dependency_prefixes = vec![temp.path().join("locked dependency")];
            let dependency = &ctx.dependency_prefixes[0];
            fs::create_dir_all(dependency.join("include")).unwrap();
            fs::create_dir_all(dependency.join("lib")).unwrap();
            fs::write(
                dependency.join("include/boba_dependency.h"),
                "int boba_dependency(void);\n#pragma comment(lib, \"boba_dependency.lib\")",
            )
            .unwrap();
            fs::write(
                dependency.join("dependency.c"),
                "int boba_dependency(void) { return 42; }",
            )
            .unwrap();
            for (tool, name, args) in [
                (
                    &toolchain.cc,
                    "cl.exe",
                    vec!["/nologo", "/c", "/Zl", "dependency.c"],
                ),
                (
                    toolchain.archiver.as_ref().unwrap(),
                    "lib.exe",
                    vec!["/nologo", "/OUT:lib/boba_dependency.lib", "dependency.obj"],
                ),
            ] {
                run_program(
                    &ctx,
                    tool,
                    name,
                    "dependency",
                    args.into_iter().map(Into::into),
                    |cmd| {
                        cmd.current_dir(dependency);
                        Ok(())
                    },
                )
                .unwrap();
            }
            let entry = if arch == Arch::Aarch64 {
                "test.sln"
            } else {
                "test.vcxproj"
            };
            ctx.options = [
                ("msbuild.project".into(), entry.into()),
                ("msbuild.artifact.bin/test.dll".into(), "test.dll".into()),
                ("msbuild.artifact.lib/test.lib".into(), "test.lib".into()),
                ("msbuild.header.include/test.h".into(), "test.h".into()),
            ]
            .into();
            fs::create_dir_all(&ctx.source_dir).unwrap();
            fs::write(
                ctx.source_dir
                    .parent()
                    .unwrap()
                    .join("Directory.Build.props"),
                DIRECTORY_PROPS.replace("BOBA_DIRECTORY_DEFINE", "BOBA_CONSUMER_DEFINE"),
            )
            .unwrap();
            fs::write(
                ctx.source_dir
                    .parent()
                    .unwrap()
                    .join("Directory.Build.targets"),
                r#"<Project><Target Name="ConsumerTarget" BeforeTargets="Build">
  <Error Text="imported consumer Directory.Build.targets" />
</Target></Project>"#,
            )
            .unwrap();
            let local_define = if arch == Arch::Aarch64 {
                fs::write(
                    ctx.source_dir.join("Directory.Build.props"),
                    DIRECTORY_PROPS,
                )
                .unwrap();
                "#ifndef BOBA_DIRECTORY_DEFINE\n#error missing package Directory.Build.props\n#endif\n"
            } else {
                ""
            };
            fs::write(
                ctx.source_dir.parent().unwrap().join("Directory.Build.rsp"),
                "/p:BobaConsumerResponse=true\n",
            )
            .unwrap();
            fs::write(ctx.source_dir.join("test.vcxproj"), PROJECT).unwrap();
            fs::write(
                ctx.source_dir.join("package-hook.props"),
                r#"<Project><PropertyGroup><BobaPackageHookLoaded>true</BobaPackageHookLoaded></PropertyGroup></Project>"#,
            )
            .unwrap();
            fs::write(ctx.source_dir.join("test.sln"), SOLUTION).unwrap();
            fs::write(
                ctx.source_dir.join("test.c"),
                format!("{local_define}#include <boba_dependency.h>\n\
                 #ifdef BOBA_CONSUMER_DEFINE\n#error imported consumer Directory.Build.props\n#endif\n\
                 #ifdef __clang__\n#error expected MSVC, not clang-cl\n#endif\n\
                 #if !defined(_DLL) || !defined(_DEBUG)\n#error expected the ABI's /MDd\n#endif\n\
                 __declspec(dllexport) int answer(void) {{ return boba_dependency(); }}"),
            )
            .unwrap();
            fs::write(ctx.source_dir.join("test.h"), "int answer(void);").unwrap();
            MsBuildBackend.configure(&ctx).unwrap();
            MsBuildBackend.build(&ctx).unwrap();
            assert!(
                ctx.build_dir.join("out/out-dir-check.txt").is_file(),
                "project wrote next to OutDir: {}",
                ctx.build_dir.join("outout-dir-check.txt").is_file()
            );

            let missing = "msbuild.artifact.bin/missing.dll";
            ctx.options.insert(missing.into(), "missing.dll".into());
            assert!(MsBuildBackend.install(&ctx).is_err());
            assert!(!ctx.install_dir.exists());
            ctx.options.remove(missing);

            let dll_path = ctx.build_dir.join("out/test.dll");
            let mut dll = fs::read(&dll_path).unwrap();
            let pe = u32::from_le_bytes(dll[0x3c..0x40].try_into().unwrap()) as usize;
            let wrong = if machine == 0xaa64 { 0x8664u16 } else { 0xaa64 };
            dll[pe + 4..pe + 6].copy_from_slice(&wrong.to_le_bytes());
            fs::write(&dll_path, &dll).unwrap();
            let error = MsBuildBackend.install(&ctx).unwrap_err().to_string();
            assert!(error.contains("wrong artifact machine"), "{error}");
            assert!(!ctx.install_dir.exists());
            dll[pe + 4..pe + 6].copy_from_slice(&machine.to_le_bytes());
            fs::write(&dll_path, &dll).unwrap();

            MsBuildBackend.install(&ctx).unwrap();
            assert!(ctx.install_dir.join("lib/test.lib").is_file());
            assert!(!ctx.install_dir.join("lib/test.exp").exists());
            assert_eq!(
                fs::read_to_string(ctx.install_dir.join("include/test.h")).unwrap(),
                "int answer(void);"
            );
            let mut installed = File::open(ctx.install_dir.join("bin/test.dll")).unwrap();
            assert_eq!(pe_machine(&mut installed).unwrap(), machine);
            eprintln!("MSBuild built and staged a DLL for {}", toolchain.target);
        }
    }

    #[cfg(windows)]
    const DIRECTORY_PROPS: &str = r#"<Project xmlns="http://schemas.microsoft.com/developer/msbuild/2003">
  <ItemDefinitionGroup><ClCompile><PreprocessorDefinitions>BOBA_DIRECTORY_DEFINE;%(PreprocessorDefinitions)</PreprocessorDefinitions></ClCompile></ItemDefinitionGroup>
</Project>"#;

    #[cfg(windows)]
    const PROJECT: &str = r#"<Project DefaultTargets="Build" InitialTargets="CheckOutDir" xmlns="http://schemas.microsoft.com/developer/msbuild/2003">
  <PropertyGroup><OutDirCheckFile>$(OutDir)out-dir-check.txt</OutDirCheckFile></PropertyGroup>
  <ItemGroup Label="ProjectConfigurations">
    <ProjectConfiguration Include="Debug|x64"><Configuration>Debug</Configuration><Platform>x64</Platform></ProjectConfiguration>
    <ProjectConfiguration Include="Debug|ARM64"><Configuration>Debug</Configuration><Platform>ARM64</Platform></ProjectConfiguration>
  </ItemGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.Default.props" />
  <PropertyGroup Label="Configuration">
    <ConfigurationType>DynamicLibrary</ConfigurationType>
    <PlatformToolset>ClangCL</PlatformToolset>
    <UseDebugLibraries>true</UseDebugLibraries>
  </PropertyGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.props" />
  <ItemGroup><ClCompile Include="test.c"><RuntimeLibrary>MultiThreaded</RuntimeLibrary></ClCompile></ItemGroup>
  <PropertyGroup><ForceImportBeforeCppTargets>$(MSBuildProjectDirectory)\package-hook.props</ForceImportBeforeCppTargets></PropertyGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.targets" />
  <Target Name="CheckOutDir">
    <Error Condition="'$(BobaConsumerResponse)' == 'true'" Text="loaded consumer Directory.Build.rsp" />
    <Error Condition="'$(BobaPackageHookLoaded)' != 'true'" Text="package ForceImportBeforeCppTargets hook was not imported" />
    <WriteLinesToFile File="$(OutDirCheckFile)" Lines="OutDir" Overwrite="true" />
  </Target>
</Project>"#;

    #[cfg(windows)]
    const SOLUTION: &str = r#"Microsoft Visual Studio Solution File, Format Version 12.00
Project("{BC8A1FFA-BEE3-4634-8014-F334798102B3}") = "test", "test.vcxproj", "{ABCD0123-ABCD-ABCD-ABCD-ABCD01234567}"
EndProject
Global
  GlobalSection(SolutionConfigurationPlatforms) = preSolution
    Debug|ARM64 = Debug|ARM64
  EndGlobalSection
  GlobalSection(ProjectConfigurationPlatforms) = postSolution
    {ABCD0123-ABCD-ABCD-ABCD-ABCD01234567}.Debug|ARM64.ActiveCfg = Debug|ARM64
    {ABCD0123-ABCD-ABCD-ABCD-ABCD01234567}.Debug|ARM64.Build.0 = Debug|ARM64
  EndGlobalSection
EndGlobal
"#;
}
