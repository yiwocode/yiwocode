//! Local-only YiwoCode service entry point.

mod bootstrap;
mod infrastructure;
mod interfaces;

use std::process::ExitCode;

fn main() -> ExitCode {
    match bootstrap::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = error.report(std::io::stderr());
            ExitCode::FAILURE
        }
    }
}
