use clap::Subcommand;
use dorn_core::Target;

use crate::Error;

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Display the host target triple.
    Show,
}

pub(crate) fn run(action: Action) -> Result<(), Error> {
    match action {
        Action::Show => println!("{}", Target::host()),
    }
    Ok(())
}
