use clap::Subcommand;

use crate::{Error, paths::CachePaths};

#[derive(Subcommand)]
pub(crate) enum Action {
    Stats,
}

pub(crate) fn run(action: Action, _paths: Option<CachePaths>) -> Result<(), Error> {
    match action {
        Action::Stats => Err(Error::Unimplemented("cache stats")),
    }
}
