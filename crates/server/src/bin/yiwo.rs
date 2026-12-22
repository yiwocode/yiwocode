//! Compose local host maintenance and the independent Rust client.

fn main() -> std::process::ExitCode {
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let words: Vec<_> = raw.iter().map(|s| s.to_str().unwrap_or("")).collect();
    if let Some(status) = yiwocode_server::usage(false, &words) {
        return status;
    }
    if words == ["setup", "--service"] {
        return yiwocode_server::service_setup();
    }
    if words == ["setup"]
        || (words.is_empty()
            && yiwocode_client::first_use()
            && yiwocode_server::local_instance(None).is_none())
    {
        return yiwocode_server::setup();
    }
    if matches!(
        words.first(),
        None | Some(&("add" | "list" | "use" | "remove" | "connect"))
    ) {
        return yiwocode_client::quick_command(&words, yiwocode_server::local_instance);
    }
    let mut args = std::env::args_os().skip(1);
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
        Some("mfa") => yiwocode_client::mfa(args),
        Some("logout") => yiwocode_client::logout(args),
        Some("status") => yiwocode_client::status(args),
        Some("login") => yiwocode_client::login(args),
        Some("server" | "admin") => yiwocode_server::maintain(),
        _ => {
            eprintln!("Unknown command. See yiwo --help");
            std::process::ExitCode::from(2)
        }
    }
}
