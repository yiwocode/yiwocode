//! YiwoCode service entry point. Network exposure requires an explicit opt-in.

fn main() -> std::process::ExitCode {
    yiwocode_server::serve()
}
