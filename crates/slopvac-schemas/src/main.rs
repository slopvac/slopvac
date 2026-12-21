//! `slopvac-schemas write`: regenerate `schemas/v3`, the reference data files and the migration
//! guide from the Rust types. `just generated` runs it and fails on any difference in git.
#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "the binary owns stdout and stderr"
)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, Command, value_parser};

fn command() -> Command {
    let root = Arg::new("root")
        .long("root")
        .value_name("DIR")
        .value_parser(value_parser!(PathBuf))
        .help("Repository root that holds schemas/v3 [default: this checkout]");
    Command::new("slopvac-schemas")
        .about("Generate the schemas/v3 JSON Schemas from the Rust types")
        .subcommand_required(true)
        .subcommand(
            Command::new("write")
                .about("Write the generated files and delete the schema files nothing generates")
                .arg(root),
        )
}

fn main() -> ExitCode {
    let matches = command().get_matches();
    let Some(("write", sub)) = matches.subcommand() else {
        return ExitCode::from(2);
    };
    let root = sub
        .get_one::<PathBuf>("root")
        .cloned()
        .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")));
    let outcome = slopvac_schemas::write(&root).map(|written| {
        for file in written.generated {
            println!("wrote {}/{}", file.dir, file.file);
        }
        for path in written.removed {
            println!("removed {}", path.display());
        }
        ExitCode::SUCCESS
    });
    outcome.unwrap_or_else(|err| {
        eprintln!("error: {err}");
        let mut source = std::error::Error::source(&err);
        while let Some(cause) = source {
            eprintln!("  caused by: {cause}");
            source = cause.source();
        }
        ExitCode::from(2)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_command_tree_is_well_formed() {
        super::command().debug_assert();
    }
}
