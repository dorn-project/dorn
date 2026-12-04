use clap::Subcommand;

use crate::Error;

#[derive(Subcommand)]
pub(crate) enum Action {
    List,
}

pub(crate) fn run(action: Action) -> Result<(), Error> {
    match action {
        Action::List => Err(Error::Unimplemented("toolchain list")),
    }
}
