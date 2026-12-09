//! `okf`: author, lint, and search OKF v0.3 bundles.

mod cli;
mod commands;
mod error;
mod output;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Cli, Command};
use crate::commands::Context;
use crate::error::{CliError, EXIT_ERROR};
use crate::output::{Output, emit};

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => {
            // `--help` and `--version` exit 0; usage errors exit 2.
            let _ = err.print();
            return ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(EXIT_ERROR));
        }
    };
    let json = cli.json;
    let output = run(cli).unwrap_or_else(|err| error_output(&err, json));
    emit(&output);
    ExitCode::from(output.code)
}

fn run(cli: Cli) -> Result<Output, CliError> {
    let ctx = Context {
        now: commands::resolve_now(cli.now.as_deref())?,
        bundle: cli.bundle,
        json: cli.json,
    };
    match &cli.command {
        Command::Init(args) => commands::init(&ctx, args),
        Command::New(args) => commands::new(&ctx, args),
        Command::Lint(args) => commands::lint(&ctx, args),
        Command::Ls(args) => commands::ls(&ctx, args),
        Command::Grep(args) => commands::grep(&ctx, args),
        Command::Read(args) => commands::read(&ctx, args),
    }
}

/// `--json` errors go to stdout as `{"error": {...}}`; text errors go to stderr.
fn error_output(err: &CliError, json: bool) -> Output {
    let code = err.exit_code();
    let message = err.to_string();
    if json {
        let value = serde_json::json!({
            "error": { "kind": err.kind(), "message": message, "exit_code": code }
        });
        if let Ok(text) = commands::json_line(&value) {
            return Output::stdout(text, code);
        }
    }
    Output::stderr(format!("okf: error: {message}\n"), code)
}
