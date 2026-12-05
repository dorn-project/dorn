use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use boba_abi::{CRuntime, CompilerFamily};
use boba_core::{Arch, Env, Os, Target};

use crate::{BuildBackend, BuildContext, Error, cmake::run_program};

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
        const PROGRAM: &str = "MSBuild.exe";
        let executable = vc_tools(&ctx.toolchain.cc)
            .and_then(|tools| tools.ancestors().nth(4))
            .map(|root| root.join("MSBuild/Current/Bin").join(PROGRAM))
            .filter(|path| path.is_file())
            .or_else(|| ctx.env.find_program(Path::new(PROGRAM)))
            .ok_or(Error::ProgramNotFound(PROGRAM))?;
        run_program(ctx, &executable, PROGRAM, "build", args, |cmd| {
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
                Ok((
                    input_file(option, root, source)?,
                    ctx.install_dir.join(destination),
                ))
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

fn build_args(ctx: &BuildContext) -> Result<Vec<OsString>, Error> {
    let platform = platform(ctx)?;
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
        "/nr:false".into(),
        format!("/m:{}", ctx.jobs.max(1)).into(),
        format!("/p:Configuration={config}").into(),
        format!("/p:Platform={platform}").into(),
        format!("/p:OutDir={out}\\").into(),
    ];
    if !ctx.dependency_prefixes.is_empty() {
        let props = std::path::absolute(ctx.build_dir.join("dependency-paths.props"))?;
        fs::write(
            &props,
            "<Project><PropertyGroup>\
             <IncludePath>$(BobaInclude);$(IncludePath)</IncludePath>\
             <LibraryPath>$(BobaLib);$(LibraryPath)</LibraryPath>\
             </PropertyGroup></Project>",
        )?;
        args.push(format!("/p:ForceImportBeforeCppTargets={}", path_property(&props)?).into());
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
            fs::write(ctx.source_dir.join("test.vcxproj"), PROJECT).unwrap();
            fs::write(ctx.source_dir.join("test.sln"), SOLUTION).unwrap();
            fs::write(
                ctx.source_dir.join("test.c"),
                "#include <boba_dependency.h>\n\
                 #if !defined(_DLL) || !defined(_DEBUG)\n#error expected the ABI's /MDd\n#endif\n\
                 __declspec(dllexport) int answer(void) { return boba_dependency(); }",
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
            MsBuildBackend.install(&ctx).unwrap();
            assert!(ctx.install_dir.join("lib/test.lib").is_file());
            assert!(!ctx.install_dir.join("lib/test.exp").exists());
            assert_eq!(
                fs::read_to_string(ctx.install_dir.join("include/test.h")).unwrap(),
                "int answer(void);"
            );
            let dll = fs::read(ctx.install_dir.join("bin/test.dll")).unwrap();
            let pe = u32::from_le_bytes(dll[0x3c..0x40].try_into().unwrap()) as usize;
            assert_eq!(&dll[pe..pe + 4], b"PE\0\0");
            assert_eq!(&dll[pe + 4..pe + 6], &machine.to_le_bytes());
            eprintln!("MSBuild built and staged a DLL for {}", toolchain.target);
        }
    }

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
    <PlatformToolset>v143</PlatformToolset>
    <UseDebugLibraries>true</UseDebugLibraries>
  </PropertyGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.props" />
  <ItemGroup><ClCompile Include="test.c"><RuntimeLibrary>MultiThreaded</RuntimeLibrary></ClCompile></ItemGroup>
  <Import Project="$(VCTargetsPath)\Microsoft.Cpp.targets" />
  <Target Name="CheckOutDir">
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
