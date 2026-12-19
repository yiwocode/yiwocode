//! Compose local host maintenance and the independent Rust client.

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("connection")) {
        yiwocode_client::connection(args)
    } else {
        yiwocode_server::maintain()
    }
}
