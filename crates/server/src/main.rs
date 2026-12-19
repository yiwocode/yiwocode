//! Local-only YiwoCode service entry point.

fn main() -> std::process::ExitCode {
    yiwocode_server::serve()
}
