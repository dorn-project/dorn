use std::path::Path;

use crate::{Error, ProbeEnv, Toolchain, ToolchainProbe, gnu};

pub struct EnvProbe;

impl ToolchainProbe for EnvProbe {
    fn name(&self) -> &'static str {
        "env-vars (CC/CXX)"
    }

    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        probe(env, gnu::identify)
    }
}

fn probe(
    env: &ProbeEnv,
    identify: impl FnOnce(&Path, &ProbeEnv) -> Result<Option<Toolchain>, Error>,
) -> Result<Vec<Toolchain>, Error> {
    let cc = env.var("CC").filter(|value| !value.is_empty());
    let cxx = env.var("CXX").filter(|value| !value.is_empty());
    if cc.is_none() && cxx.is_none() {
        return Ok(Vec::new());
    }
    let lookup = |program: &str| {
        gnu::lookup(Path::new(program), env)
            .ok_or_else(|| Error::CompilerNotFound(program.to_owned()))
    };
    let cc = lookup(cc.unwrap_or("cc"))?;
    let Some(mut toolchain) = identify(&cc, env)? else {
        return Ok(Vec::new());
    };
    if let Some(cxx) = cxx {
        toolchain.cxx = Some(lookup(cxx)?);
    }
    Ok(vec![toolchain])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gnu::tests::executable_fixture;
    use boba_abi::{CompilerFamily, CompilerId};
    use boba_core::{Target, Version};

    #[test]
    fn respects_explicit_compilers_and_errors_on_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let cc = executable_fixture(dir.path(), "selected cc");
        let cxx = executable_fixture(dir.path(), "selected-cxx");
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            vars: [
                ("CC".into(), cc.to_str().unwrap().into()),
                ("CXX".into(), "selected-cxx".into()),
            ]
            .into(),
        };
        let identify = |path: &Path, _: &ProbeEnv| {
            Ok(Some(Toolchain {
                compiler: CompilerId {
                    family: CompilerFamily::Gcc,
                    version: Version::new(13, 1, 0),
                },
                cc: path.into(),
                cxx: None,
                linker: None,
                archiver: None,
                target: Target::host(),
                runtime: None,
                cxx_stdlib: None,
                apple_sdk: None,
            }))
        };
        let found = probe(&env, identify).unwrap();
        assert_eq!(found[0].cc, cc);
        assert_eq!(
            std::fs::canonicalize(found[0].cxx.as_ref().unwrap()).unwrap(),
            std::fs::canonicalize(cxx).unwrap()
        );
        let missing = ProbeEnv {
            vars: [("CC".into(), "absent".into())].into(),
            ..env
        };
        assert!(
            matches!(probe(&missing, identify), Err(Error::CompilerNotFound(name)) if name == "absent")
        );
        assert!(probe(&ProbeEnv::default(), identify).unwrap().is_empty());
    }
}
