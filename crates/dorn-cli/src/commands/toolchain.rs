use clap::Subcommand;
use dorn_abi::CompilerFamily;
use dorn_toolchain::{Error as ProbeError, ProbeEnv, detect};

use crate::Error;

#[derive(Subcommand)]
pub(crate) enum Action {
    /// List detected C and C++ toolchains.
    List,
}

pub(crate) fn run(action: Action, verbose: u8) -> Result<(), Error> {
    match action {
        Action::List => {
            let (candidates, errors) = detect(&ProbeEnv::from_process());
            for candidate in candidates {
                let family = match candidate.compiler.family {
                    CompilerFamily::Gcc => "gcc",
                    CompilerFamily::Clang => "clang",
                    CompilerFamily::AppleClang => "apple-clang",
                    CompilerFamily::Msvc => "msvc",
                    CompilerFamily::ClangCl => "clang-cl",
                };
                println!(
                    "{family} {} {} {}",
                    candidate.compiler.version,
                    candidate.target,
                    candidate.cc.display()
                );
            }
            for error in errors {
                if verbose != 0 || !matches!(error, ProbeError::Unimplemented(_)) {
                    eprintln!("warning: {error}");
                }
            }
            Ok(())
        }
    }
}
