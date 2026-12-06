use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

use clap::{Arg, Command};

use super::{AFTER_HELP, Cli, CommandFactory};

const EXAMPLES: &[(&str, &str, &[&str])] = &[
    ("init", "dorn init my-project", &["lock", "config"]),
    ("lock", "dorn lock\ndorn lock --locked", &["fetch", "sbom"]),
    ("fetch", "dorn fetch", &["lock", "build"]),
    (
        "build",
        "dorn build --profile debug --compile-commands",
        &["fetch", "install"],
    ),
    (
        "install",
        "dorn install --profile release\ndorn install --verify",
        &["build", "uninstall"],
    ),
    (
        "uninstall",
        "dorn uninstall example/greet",
        &["install", "publish"],
    ),
    (
        "publish",
        "# From a copy of the examples/c-recipe directory:\ndorn --manifest-path libgreet/dorn.toml publish --registry app/registry",
        &["install", "migrate"],
    ),
    (
        "migrate",
        "dorn migrate conan conanfile.txt --out migrated",
        &["init", "lock"],
    ),
    (
        "sbom",
        "dorn sbom --format cyclonedx-json > sbom.json",
        &["lock", "fetch"],
    ),
    ("toolchain", "dorn -v toolchain list", &["abi", "build"]),
    (
        "cache",
        "dorn cache stats\ndorn cache gc --dry-run\ndorn cache verify",
        &["build", "config"],
    ),
    ("abi", "dorn abi show", &["toolchain", "config"]),
    ("config", "dorn config --json", &["abi", "cache"]),
    (
        "completions",
        "dorn completions bash > dorn.bash",
        &["config", "init"],
    ),
];

fn visible_commands(command: &Command) -> impl Iterator<Item = &Command> {
    command
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set() && sub.get_name() != "help")
}

fn local_args(command: &Command) -> impl Iterator<Item = &Arg> {
    command
        .get_arguments()
        .filter(|arg| !arg.is_global_set() && !arg.is_hide_set())
        .filter(|arg| !matches!(arg.get_id().as_str(), "help" | "version"))
}

fn long_flag(arg: &Arg) -> Option<String> {
    arg.get_long().map(|name| format!("--{name}"))
}

fn short_flag(arg: &Arg) -> Option<String> {
    arg.get_short().map(|name| format!("-{name}"))
}

fn value_name(arg: &Arg) -> String {
    arg.get_value_names().map_or_else(
        || arg.get_id().as_str().to_ascii_uppercase(),
        |names| {
            names
                .iter()
                .map(|name| name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        },
    )
}

fn synopsis(command: &Command, name: &str) -> String {
    let mut usage = name.to_owned();
    if command.get_arguments().any(Arg::is_global_set)
        || local_args(command).any(|arg| !arg.is_required_set() && !arg.is_positional())
    {
        usage.push_str(" [OPTIONS]");
    }
    for arg in local_args(command).filter(|arg| arg.is_required_set() && !arg.is_positional()) {
        let flag = long_flag(arg).or_else(|| short_flag(arg)).unwrap();
        write!(usage, " {flag}").unwrap();
        if arg.get_action().takes_values() {
            write!(usage, " <{}>", value_name(arg)).unwrap();
        }
    }
    for arg in command.get_positionals().filter(|arg| !arg.is_hide_set()) {
        let value = value_name(arg);
        if arg.is_required_set() {
            write!(usage, " <{value}>").unwrap();
        } else {
            write!(usage, " [{value}]").unwrap();
        }
    }
    if visible_commands(command).next().is_some() {
        usage.push_str(if command.is_subcommand_required_set() {
            " <COMMAND>"
        } else {
            " [COMMAND]"
        });
    }
    usage
}

fn cell(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "\\|")
        .replace('\n', " ")
}

fn code_list<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values
        .map(|value| format!("`{value}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn description(arg: &Arg) -> String {
    let mut text = arg.get_help().map(ToString::to_string).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('.') {
        text.push('.');
    }
    let values = arg
        .get_value_parser()
        .possible_values()
        .filter(|_| arg.get_action().takes_values() && !arg.is_hide_possible_values_set());
    if let Some(values) = values {
        let values = values
            .filter(|value| !value.is_hide_set())
            .collect::<Vec<_>>();
        let choices = code_list(values.iter().map(|value| value.get_name()));
        if !choices.is_empty() {
            write!(text, " Values: {choices}.").unwrap();
        }
    }
    cell(text.trim())
}

fn default_value(arg: &Arg) -> String {
    let defaults = code_list(
        arg.get_default_values()
            .iter()
            .map(|value| value.to_str().unwrap()),
    );
    if arg.is_required_set() || defaults.is_empty() {
        "—".into()
    } else {
        cell(&defaults)
    }
}

fn render_options<'a>(out: &mut String, options: impl Iterator<Item = &'a Arg>, global: bool) {
    out.push_str("| Option | Argument | Default |");
    if !global {
        out.push_str(" Required |");
    }
    out.push_str(" Description |\n| --- | --- | --- |");
    if !global {
        out.push_str(" --- |");
    }
    out.push_str(" --- |\n");
    for arg in options {
        let flags = [short_flag(arg), long_flag(arg)];
        let flags = code_list(flags.iter().filter_map(|flag| flag.as_deref()));
        let argument = if arg.get_action().takes_values() {
            format!("`<{}>`", value_name(arg))
        } else {
            "—".into()
        };
        write!(out, "| {flags} | {argument} | {} |", default_value(arg)).unwrap();
        if !global {
            write!(
                out,
                " {} |",
                if arg.is_required_set() { "Yes" } else { "No" }
            )
            .unwrap();
        }
        writeln!(out, " {} |", description(arg)).unwrap();
    }
}

fn render_usage(out: &mut String, command: &Command, name: &str, heading: &str) {
    writeln!(
        out,
        "\n{heading} Synopsis\n\n```sh\n{}\n```",
        synopsis(command, name)
    )
    .unwrap();
    if command.get_positionals().any(|arg| !arg.is_hide_set()) {
        writeln!(out, "\n{heading} Arguments\n\n| Name | Required | Default | Description |\n| --- | --- | --- | --- |").unwrap();
        for arg in command.get_positionals().filter(|arg| !arg.is_hide_set()) {
            writeln!(
                out,
                "| `{}` | {} | {} | {} |",
                value_name(arg),
                if arg.is_required_set() { "Yes" } else { "No" },
                default_value(arg),
                description(arg)
            )
            .unwrap();
        }
    }
    let options = || local_args(command).filter(|arg| !arg.is_positional());
    if options().next().is_some() {
        writeln!(out, "\n{heading} Options\n").unwrap();
        render_options(out, options(), false);
    }
}

fn about(command: &Command) -> String {
    command
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default()
}

fn header(title: &str, description: &str) -> String {
    let description = serde_json::to_string(description).unwrap();
    format!("---\ntitle: {title}\ndescription: {description}\n---\n\n# {title}\n\n")
}

fn render_page(command: &Command, example: &str, related: &[&str]) -> String {
    let name = format!("dorn {}", command.get_name());
    let mut out = header(&name, &about(command));
    writeln!(
        out,
        "{}.",
        command
            .get_long_about()
            .or_else(|| command.get_about())
            .unwrap()
            .to_string()
            .trim_end_matches('.')
    )
    .unwrap();
    render_usage(&mut out, command, &name, "##");
    out.push_str("\nAlso accepts [global options](./index.md#global-options).\n");
    for sub in visible_commands(command) {
        let subname = format!("{name} {}", sub.get_name());
        writeln!(
            out,
            "\n## `{subname}`\n\n{}.",
            about(sub).trim_end_matches('.')
        )
        .unwrap();
        render_usage(&mut out, sub, &subname, "###");
    }
    writeln!(
        out,
        "\n## Examples\n\n```sh\n{example}\n```\n\n## See also\n"
    )
    .unwrap();
    for name in related {
        writeln!(out, "- [`dorn {name}`](./{name}.md)").unwrap();
    }
    out
}

fn render_index(command: &Command, commands: &[&Command]) -> String {
    let mut out = header(
        "CLI reference",
        "Dorn commands, global options, and exit codes.",
    );
    writeln!(out, "Dorn is a deterministic, target-aware C and C++ package manager.\n\n## Synopsis\n\n```sh\n{}\n```", synopsis(command, command.get_name())).unwrap();
    out.push_str("\n## Commands\n\n| Command | Description |\n| --- | --- |\n");
    for cmd in commands {
        let name = cmd.get_name();
        writeln!(
            out,
            "| [`dorn {name}`](./{name}.md) | {} |",
            cell(&about(cmd))
        )
        .unwrap();
    }
    out.push_str("\nUse `dorn --version` to print the installed version and `dorn help <COMMAND>` or `--help` to show usage.\n\n## Global options\n\nThese options apply to all commands. The table shows parser defaults; environment variables and user configuration can affect the effective settings.\n\n");
    render_options(
        &mut out,
        command
            .get_arguments()
            .filter(|arg| arg.is_global_set() && !arg.is_hide_set()),
        true,
    );
    out.push_str("\n## Exit codes\n\n| Code | Meaning |\n| --- | --- |\n");
    for line in AFTER_HELP.split_once("\nExit codes:\n").unwrap().1.lines() {
        let (code, meaning) = line.trim().split_once("  ").unwrap();
        writeln!(out, "| `{code}` | {} |", cell(meaning)).unwrap();
    }
    out
}

#[test]
fn cli_reference_matches_clap() {
    let mut command = Cli::command();
    command.build();
    let commands = EXAMPLES
        .iter()
        .map(|(name, _, _)| {
            visible_commands(&command)
                .find(|cmd| cmd.get_name() == *name)
                .unwrap_or_else(|| panic!("Remove stale CLI example for dorn {name}"))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        commands
            .iter()
            .map(|cmd| cmd.get_name())
            .collect::<BTreeSet<_>>(),
        visible_commands(&command).map(Command::get_name).collect(),
        "Every visible command needs an example"
    );
    let mut generated = vec![("index.md".to_owned(), render_index(&command, &commands))];
    for (cmd, (name, example, related)) in commands.iter().zip(EXAMPLES) {
        generated.push((format!("{name}.md"), render_page(cmd, example, related)));
    }
    let mut meta = String::from("{\n  \"title\": \"Commands\",\n  \"pages\": [\n    \"index\"");
    for cmd in &commands {
        write!(meta, ",\n    \"{}\"", cmd.get_name()).unwrap();
    }
    meta.push_str("\n  ]\n}\n");
    generated.push(("meta.json".into(), meta));

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli");
    let update = std::env::var_os("DORN_UPDATE_CLI_REFERENCE").as_deref() == Some("1".as_ref());
    let regenerate = "DORN_UPDATE_CLI_REFERENCE=1 cargo test -p dorn-cli --locked --lib cli_reference_matches_clap";
    if update {
        fs::create_dir_all(&dir).unwrap();
    }
    for (file, expected) in &generated {
        let path = dir.join(file);
        if update {
            fs::write(&path, expected).unwrap();
        }
        let actual = fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!("{}: {error}; regenerate with {regenerate}", path.display())
        });
        assert_eq!(
            actual.replace("\r\n", "\n"),
            *expected,
            "{file} is stale; regenerate with {regenerate}"
        );
    }
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "md") {
            assert!(
                generated
                    .iter()
                    .any(|(file, _)| path.file_name().unwrap() == file.as_str()),
                "Remove stale CLI reference page: {}",
                path.display()
            );
        }
    }
}
