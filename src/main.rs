//! The `upgr` executable; all logic lives in the library crate.

use std::process::ExitCode;

fn main() -> ExitCode {
    upgr::cli::main(upgr::cli::parse())
}
