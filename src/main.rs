//! The `upgr` executable; all logic lives in the library crate.

use std::process::ExitCode;

fn main() -> ExitCode {
    // Within a task upgr also stands in for sudo or pkexec, under their name.
    if let Some(code) = upgr::cli::stand_in() {
        return code;
    }
    upgr::cli::main(upgr::cli::parse())
}
