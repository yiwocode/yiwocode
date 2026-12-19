//! Host maintenance only. No remote client or network dispatch.

fn main() -> std::process::ExitCode {
    yiwocode_server::maintain()
}
