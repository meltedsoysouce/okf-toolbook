//! `okf`: author, lint, and search OKF v0.3 bundles.

use clap::Parser;

#[derive(Parser)]
#[command(name = "okf", version, about)]
struct Cli {}

#[expect(
    clippy::print_stdout,
    reason = "okf-cli is the only crate allowed to write to stdout"
)]
fn main() {
    let Cli {} = Cli::parse();
    println!("okf {}: no subcommands yet", env!("CARGO_PKG_VERSION"));
}
