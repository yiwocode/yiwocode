//! The test re-executes itself as a bounded, credential-free fixture so the
//! entire argv, stdin, stdout and exit status cross a real process boundary.
use serde_json::json;
use std::{
    env,
    io::{Read, Write},
    num::NonZeroU64,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use yiwocode_server::{Grok, GrokError, GrokOutcome};

const ID: &str = "12345678-1234-4123-8123-123456789abc";
const MODE: &str = "YIWOCODE_GROK_PROCESS_FIXTURE";

fn fixture(mode: &str) {
    let args: Vec<_> = env::args().skip(1).collect();
    let mut input = String::new();
    std::io::stdin()
        .take(100)
        .read_to_string(&mut input)
        .unwrap();
    let resumed = matches!(mode, "second" | "truncated");
    let selector = if resumed { "--resume" } else { "--session-id" };
    assert_eq!(
        args,
        [
            "--output-format",
            "streaming-json",
            "--no-memory",
            "--no-subagents",
            "--disable-web-search",
            "--tools",
            "write",
            "--deny",
            "write",
            "--permission-mode",
            "dontAsk",
            "-p",
            "-",
            selector,
            ID
        ]
    );
    assert_eq!(input, format!("synthetic {mode}\n"));
    if mode == "cancel" {
        thread::sleep(Duration::from_secs(8));
        return;
    }
    let request = if resumed {
        "12345678-1234-4123-8123-123456789abd"
    } else {
        "12345678-1234-4123-8123-123456789abe"
    };
    println!("{}", json!({"type":"text","data":mode}));
    let end = json!({"type":"end","sessionId":ID,"requestId":request,"cwd":"/work","stopReason":"end_turn"});
    if mode == "truncated" {
        print!("{end}");
        return;
    }
    println!("{end}");
    if mode == "abnormal" {
        std::io::stdout().flush().unwrap();
        std::process::exit(3);
    }
}

fn run(mut g: Grok, generation: u64, mode: &str) -> Result<GrokOutcome, GrokError> {
    let input = g.prompt(&format!("synthetic {mode}"))?;
    let mut child = Command::new(env::current_exe().unwrap())
        .env_clear()
        .env(MODE, mode)
        .args(g.args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    if mode == "cancel" {
        g.close();
        child.kill().unwrap();
    }
    // All fixture outputs are below 512 bytes. No external CLI is launched.
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("fixture timed out")
        }
        thread::sleep(Duration::from_millis(2));
    }
    let output = child.wait_with_output().unwrap();
    if mode == "abnormal" {
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stdout.ends_with(b"\n"));
    } else if mode == "cancel" {
        assert!(!output.status.success())
    } else {
        assert!(output.status.success())
    }
    for chunk in output.stdout.chunks(5) {
        g.feed(generation, chunk)?;
    }
    g.finish(output.status.success())
}

fn fresh() -> Grok {
    Grok::new(NonZeroU64::MIN, "binding", "/work", ID).unwrap()
}
fn second() -> Grok {
    let GrokOutcome::Completed { text, resume } = run(fresh(), 1, "first").unwrap() else {
        panic!("first turn failed")
    };
    assert_eq!(text, "first");
    resume
        .resume(NonZeroU64::new(2).unwrap(), "binding", "/work")
        .unwrap()
}

fn main() {
    if let Ok(mode) = env::var(MODE) {
        return fixture(&mode);
    }
    assert!(
        matches!(run(second(),2,"second"),Ok(GrokOutcome::Completed{text,..}) if text=="second")
    );
    for outcome in [
        run(second(), 2, "truncated"),
        run(fresh(), 1, "abnormal"),
        run(fresh(), 1, "cancel"),
    ] {
        assert!(matches!(outcome, Err(GrokError::Uncertain)));
    }
    println!("Grok fixtures passed explicit resume, truncation, abnormal exit and cancellation");
}
