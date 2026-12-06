use std::{fmt::Write, fs, path::Path};

use super::{Cli, CommandFactory};

fn render_command(command: &mut clap::Command, reference: &mut String) {
    let name = command.get_bin_name().unwrap_or_else(|| command.get_name());
    write!(reference, "\n## `{name}`\n\n```text\n").unwrap();
    for line in command.render_long_help().to_string().lines() {
        writeln!(reference, "{}", line.trim_end()).unwrap();
    }
    writeln!(reference, "```").unwrap();

    for subcommand in command.get_subcommands_mut() {
        if !subcommand.is_hide_set() && subcommand.get_name() != "help" {
            render_command(subcommand, reference);
        }
    }
}

#[test]
fn cli_reference_matches_clap() {
    let mut command = Cli::command().term_width(80).disable_colored_help(true);
    command.build();
    let mut reference = String::from(
        "---\ntitle: CLI reference\ndescription: Commands, options and usage generated from Dorn's CLI.\n---\n\n\
         # CLI reference\n\nGenerated from Dorn's command definitions. To regenerate from the repository root:\n\n\
         ```sh\nDORN_UPDATE_CLI_REFERENCE=1 cargo test -p dorn-cli --locked --lib cli_reference_matches_clap\n```\n",
    );
    render_command(&mut command, &mut reference);

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md");
    if std::env::var_os("DORN_UPDATE_CLI_REFERENCE").as_deref() == Some("1".as_ref()) {
        fs::write(&path, &reference).unwrap();
    }
    let checked_in = fs::read_to_string(path).unwrap();
    assert_eq!(
        checked_in.replace("\r\n", "\n"),
        reference,
        "CLI reference is stale; regenerate with DORN_UPDATE_CLI_REFERENCE=1"
    );
}
