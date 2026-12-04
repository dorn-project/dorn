use clap::Subcommand;

use crate::Error;

#[derive(Subcommand)]
pub(crate) enum Action {
    Stats,
}

pub(crate) fn run(action: Action) -> Result<(), Error> {
    match action {
        Action::Stats => Err(Error::Unimplemented("cache stats")),
    }
}
