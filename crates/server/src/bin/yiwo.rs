//! Compose local host maintenance and the independent Rust client.

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.len() == 0 {
        return yiwocode_client::terminal();
    }
    match args.next().and_then(|s| s.into_string().ok()).as_deref() {
        Some("connection") => yiwocode_client::connection(args),
        Some("script") => yiwocode_client::script(args),
        Some("file") => yiwocode_client::file(args),
        Some("project") => yiwocode_client::project(args),
        Some(group @ ("user" | "member" | "device" | "audit")) => {
            yiwocode_client::administration(group, args)
        }
        Some("notifications") => yiwocode_client::notifications(args),
        Some("settings") => yiwocode_client::settings(args),
        Some("profile") => yiwocode_client::profile(args),
        Some("session") => yiwocode_client::session(args),
        Some("login") => yiwocode_client::login(args),
        _ => yiwocode_server::maintain(),
    }
}
