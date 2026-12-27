use super::*;
use std::os::unix::fs::symlink;

#[tokio::test]
async fn only_an_approved_file_change_reports_a_patch() {
    let path = env::temp_dir().join(format!("workspace-{}", getrandom::u64().unwrap()));
    data::create_directory(&path).unwrap();
    let dir = Directory(path);
    let Some(mut w) = Workspace::open(&dir.0, &dir.0, "Pi").unwrap() else {
        return;
    };
    let addr = w.directory().join("call");
    let fd = fs::File::open(addr.parent().unwrap()).unwrap();
    for (index, allow) in [(1, false), (2, true)] {
        let mut peer = UnixStream::connect(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))
            .await
            .unwrap();
        peer.write_all(
            b"{\"name\":\"write\",\"args\":{\"path\":\"example\",\"content\":\"hello\"}}\n",
        )
        .await
        .unwrap();
        assert!(matches!(
            w.next().await.unwrap(),
            Event::Tool {
                stage: ToolStage::Started(_),
                ..
            }
        ));
        assert!(
            matches!(w.next().await.unwrap(),Event::Approval{key,allow:true,detail} if key==index && detail.contains("hello"))
        );
        assert!(!dir.0.join("example").exists());
        assert!(w.decide(index + 1, true).await.is_err());
        w.decide(index, allow).await.unwrap();
        assert!(w.decide(index, true).await.is_err());
        assert!(matches!(w.next().await.unwrap(), Event::Resolved(_)));
        let result = w.next().await.unwrap();
        if allow {
            assert!(matches!(
                result,
                Event::Tool {
                    stage: ToolStage::Completed(Some(0)),
                    ..
                }
            ));
            assert!(!w.idle());
            assert!(
                matches!(w.next().await.unwrap(),Event::Diff{revision:2,text} if text.contains("+++ b/example\n") && text.contains("+hello\n"))
            );
            assert_eq!(fs::read(dir.0.join("example")).unwrap(), b"hello");
        } else {
            assert!(matches!(
                result,
                Event::Tool {
                    stage: ToolStage::Failed,
                    ..
                }
            ));
            assert!(!dir.0.join("example").exists());
        }
        assert!(w.idle());
    }
    drop(w);
    assert!(!addr.exists());
}

#[test]
fn unsupported_previews_never_authorize_a_launch() {
    for path in [
        "../f",
        "/abs",
        ".git/config",
        "a/../b",
        "a\nname",
        "a\u{202e}b",
    ] {
        assert!(Action::Read { path: path.into() }.preview().is_none());
    }
    assert!(
        Action::Run {
            command: "echo \u{1b}".into()
        }
        .preview()
        .is_none()
    );
}

#[tokio::test]
async fn command_and_file_tools_are_confined_to_the_selected_workspace() {
    if !Path::new("/usr/bin/bwrap").is_file() || !Path::new("/usr/bin/python3").is_file() {
        return;
    }
    let dir = env::temp_dir().join(format!("work-{}", getrandom::u64().unwrap()));
    data::create_directory(&dir).unwrap();
    let parent = Directory(dir);
    let root = parent.0.join("root");
    data::create_directory(&root).unwrap();
    let outside = parent.0.join("other");
    fs::write(&outside, "private").unwrap();
    symlink(&outside, root.join("link")).unwrap();
    fs::write(root.join(".git"), "private").unwrap();
    let run = |cmd: &str| Action::Run {
        command: cmd.into(),
    };
    let read = |path: &str| Action::Read { path: path.into() };
    let check = run(
        "test ! -s .git && test ! -f link && test ! -f ../other && test ! -d /home && test -z \"$RPI_CODING_AGENT_DIR\" && echo DONE",
    );
    assert_eq!(
        sandbox::finish(check.launch(&root).await.unwrap())
            .await
            .unwrap(),
        (Some(0), "DONE\n".into())
    );
    fs::hard_link(&outside, root.join("alias")).unwrap();
    for action in [
        read("link"),
        read("alias"),
        run("echo changed > alias"),
        Action::Write {
            path: "alias".into(),
            content: "changed".into(),
        },
    ] {
        let (code, output) = sandbox::finish(action.launch(&root).await.unwrap())
            .await
            .unwrap();
        assert_ne!(code, Some(0));
        assert!(!output.contains("private"));
    }
    assert_eq!(fs::read(&outside).unwrap(), b"private");
}

#[tokio::test]
async fn command_output_is_never_a_patch_and_a_withdrawn_call_cannot_run() {
    let dir = env::temp_dir().join(format!("work-{}", getrandom::u64().unwrap()));
    data::create_directory(&dir).unwrap();
    let dir = Directory(dir);
    let root = dir.0.join("checkout");
    data::create_directory(&root).unwrap();
    let Some(mut w) = Workspace::open(&dir.0, &root, "RPi").unwrap() else {
        return;
    };
    let fd = fs::File::open(w.directory()).unwrap();
    let addr = format!("/proc/self/fd/{}/call", fd.as_raw_fd());
    for (key, command) in [(1, "echo diff --git a/f b/f"), (2, "touch withdrawn")] {
        let mut peer = UnixStream::connect(&addr).await.unwrap();
        let req = serde_json::json!({"name":"run","args":{"command":command}});
        peer.write_all(format!("{req}\n").as_bytes()).await.unwrap();
        assert!(matches!(w.next().await.unwrap(), Event::Tool { .. }));
        assert!(matches!(
            w.next().await.unwrap(),
            Event::Approval { allow: true, .. }
        ));
        if key == 2 {
            drop(peer);
            assert!(w.decide(key, true).await.is_err());
            assert!(!root.join("withdrawn").exists());
            return;
        }
        w.decide(key, true).await.unwrap();
        assert!(matches!(w.next().await.unwrap(), Event::Resolved(1)));
        assert!(
            matches!(w.next().await.unwrap(),Event::Tool{stage:ToolStage::Completed(Some(0)),text,..} if text.contains("diff --git"))
        );
        assert!(w.idle());
    }
}

#[tokio::test]
async fn large_reads_and_commands_report_omissions_and_preserve_diagnostics() {
    if !Path::new("/usr/bin/bwrap").is_file() || !Path::new("/usr/bin/python3").is_file() {
        return;
    }
    let root = env::temp_dir().join(format!("output-{}", getrandom::u64().unwrap()));
    data::create_directory(&root).unwrap();
    let root = Directory(root);
    fs::write(root.0.join("large"), "a".repeat(9000)).unwrap();
    let read = Action::Read {
        path: "large".into(),
    };
    let (code, body) = sandbox::finish(read.launch(&root.0).await.unwrap())
        .await
        .unwrap();
    assert_eq!(code, Some(0));
    assert!(body.contains("[output truncated]"));
    let cmd = Action::Run {
        command: "cat large; echo diagnostic >&2; exit 9".into(),
    };
    let (code, body) = sandbox::finish(cmd.launch(&root.0).await.unwrap())
        .await
        .unwrap();
    assert_eq!(code, Some(9));
    assert!(body.contains("[output truncated]") && body.contains("diagnostic"));
}

#[tokio::test]
async fn sdk_save_requires_the_approved_preimage_and_preserves_native_bytes() {
    if !sandbox::available().await {
        return;
    }
    let dir = env::temp_dir().join(format!("sdk-save-{}", getrandom::u64().unwrap()));
    data::create_directory(&dir).unwrap();
    let root = Directory(dir);
    let file = root.0.join("example");
    let before = "one\r\ntwo\r\nthree\r\n";
    let content = "ONE\r\ntwo\r\nTHREE\r\n";
    let save: Action = serde_json::from_value(serde_json::json!({
        "name":"save", "args":{"path":"example","before":before,"content":content}
    }))
    .unwrap();
    let (_, preview) = save.preview().unwrap();
    assert!(preview.contains("-one") && preview.contains("+THREE"));
    fs::write(&file, "EXTERNAL").unwrap();
    let (code, _) = sandbox::finish(save.launch(&root.0).await.unwrap())
        .await
        .unwrap();
    assert_ne!(code, Some(0));
    assert_eq!(fs::read(&file).unwrap(), b"EXTERNAL");
    fs::write(&file, before).unwrap();
    let (code, _) = sandbox::finish(save.launch(&root.0).await.unwrap())
        .await
        .unwrap();
    assert_eq!(code, Some(0));
    assert_eq!(fs::read(&file).unwrap(), content.as_bytes());
}

#[tokio::test]
async fn pi_bash_bounds_short_lines_before_the_sdk_can_spool_to_disk() {
    if !sandbox::available().await {
        return;
    }
    let dir = env::temp_dir().join(format!("pi-lines-{}", getrandom::u64().unwrap()));
    data::create_directory(&dir).unwrap();
    let dir = Directory(dir);
    let root = dir.0.join("project");
    data::create_directory(&root).unwrap();
    let mut workspace = Workspace::open(&dir.0, &root, "Pi").unwrap().unwrap();
    let fd = fs::File::open(workspace.directory()).unwrap();
    let mut peer = UnixStream::connect(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))
        .await
        .unwrap();
    let command = "yes a | head -n 1300; yes b | head -n 1100 >&2; echo last >&2; exit 7";
    let req = serde_json::json!({"name":"bash","args":{"command":command}});
    peer.write_all(format!("{req}\n").as_bytes()).await.unwrap();
    assert!(matches!(
        workspace.next().await.unwrap(),
        Event::Tool { .. }
    ));
    assert!(matches!(
        workspace.next().await.unwrap(),
        Event::Approval { allow: true, .. }
    ));
    workspace.decide(1, true).await.unwrap();
    assert!(matches!(
        workspace.next().await.unwrap(),
        Event::Resolved(1)
    ));
    assert!(matches!(
        workspace.next().await.unwrap(),
        Event::Tool {
            stage: ToolStage::Failed,
            ..
        }
    ));
    let mut line = String::new();
    BufReader::new(peer).read_line(&mut line).await.unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["exitCode"], 7);
    let output = reply["data"].as_str().unwrap();
    assert!(output.len() < 8192 && output.split('\n').count() < 2000);
    assert!(output.starts_with("a\n") && output.contains("[output truncated]"));
    assert!(output.contains("[stderr]") && output.trim_end().ends_with("last"));
}

#[test]
fn pi_search_previews_cover_the_actual_tool_arguments() {
    let action = |args| {
        serde_json::from_value::<Action>(serde_json::json!({"name":"search","args":args})).ok()
    };
    for tool in ["ls", "find", "grep"] {
        let mut args = serde_json::json!({"tool":tool,"path":".","limit":7});
        if tool != "ls" {
            args["pattern"] = serde_json::json!("marker");
        }
        let (kind, preview) = action(args.clone())
            .and_then(|a| a.preview())
            .expect("search");
        assert_eq!(kind, "Search");
        assert!(preview.contains(tool) && preview.contains('7'));
        for path in [
            "../outside",
            "/abs",
            ".git/config",
            "path\nother",
            "a/../b",
            "~/home",
        ] {
            args["path"] = serde_json::json!(path);
            assert!(action(args.clone()).and_then(|a| a.preview()).is_none());
        }
    }
    for args in [
        serde_json::json!({"tool":"grep","path":".","pattern":"x","context":999999}),
        serde_json::json!({"tool":"find","path":".","pattern":"x","program":"other"}),
        serde_json::json!({"tool":"ls","path":".","limit":0}),
    ] {
        assert!(action(args).and_then(|a| a.preview()).is_none());
    }
}

#[tokio::test]
async fn a_direct_pi_command_cannot_request_a_different_operation() {
    let path = env::temp_dir().join(format!("shell-{}", getrandom::u64().unwrap()));
    data::create_directory(&path).unwrap();
    let dir = Directory(path);
    for command in ["printf approved", "printf changed"] {
        let Some(mut w) = Workspace::open(&dir.0, &dir.0, "Pi").unwrap() else {
            return;
        };
        w.direct_shell("printf approved");
        let fd = fs::File::open(w.directory()).unwrap();
        let mut peer = UnixStream::connect(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))
            .await
            .unwrap();
        let line = serde_json::json!({"name":"bash","args":{"command":command}});
        peer.write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        if command.ends_with("changed") {
            assert!(w.next().await.is_err());
        } else {
            assert!(matches!(w.next().await, Ok(Event::Tool { .. })));
            assert!(
                matches!(w.next().await, Ok(Event::Approval{detail,allow:true,..}) if detail.contains("Excluded from model context") && detail.contains(command))
            );
        }
    }
}

#[tokio::test]
async fn host_tool_decisions_are_bound_to_one_pi_call() {
    let path = env::temp_dir().join(format!("host-{}", getrandom::u64().unwrap()));
    data::create_directory(&path).unwrap();
    let dir = Directory(path);
    let Some(mut w) = Workspace::open(&dir.0, &dir.0, "Pi").unwrap() else {
        return;
    };
    for allow in [false, true] {
        let fd = fs::File::open(w.directory()).unwrap();
        let mut peer = UnixStream::connect(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))
            .await
            .unwrap();
        peer.write_all(b"{\"name\":\"host\",\"args\":{\"tool\":\"mcp__atlas__color\",\"input\":{\"key\":\"blue\"}}}\n").await.unwrap();
        assert!(matches!(w.next().await, Ok(Event::Tool { .. })));
        let Event::Approval {
            key,
            detail,
            allow: true,
        } = w.next().await.unwrap()
        else {
            panic!("missing host decision")
        };
        assert!(
            detail.contains("Host access")
                && detail.contains("mcp__atlas__color")
                && detail.contains("\"key\":\"blue\"")
        );
        w.decide(key, allow).await.unwrap();
        assert!(w.decide(key, true).await.is_err());
        assert!(matches!(w.next().await, Ok(Event::Resolved(_))));
        let receipt = async {
            let mut reader = BufReader::new(peer);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, if allow { "allow\n" } else { "deny\n" });
            if allow {
                reader.get_mut().write_all(b"ok\n").await.unwrap();
            }
        };
        let (out, ()) = tokio::join!(w.next(), receipt);
        assert!(
            matches!(
                out,
                Ok(Event::Tool {
                    stage: ToolStage::Completed(None),
                    ..
                })
            ) == allow
        );
    }
}

#[tokio::test]
async fn direct_extension_decisions_require_exact_command_and_source() {
    let path = env::temp_dir().join(format!("extension-{}", getrandom::u64().unwrap()));
    data::create_directory(&path).unwrap();
    let dir = Directory(path);
    for (expected, actual, source, valid) in [
        ("list", "list", "notes.ts", false),
        ("/note blue", "/note blue", "", false),
        ("/note blue", "/note red", "notes.ts", false),
        ("/note blue", "/note blue", "notes.ts", true),
    ] {
        let Some(mut w) = Workspace::open(&dir.0, &dir.0, "Pi").unwrap() else {
            return;
        };
        w.direct_extension(expected);
        let fd = fs::File::open(w.directory()).unwrap();
        let mut peer = UnixStream::connect(format!("/proc/self/fd/{}/call", fd.as_raw_fd()))
            .await
            .unwrap();
        let line = serde_json::json!({"name":"host","args":{"tool":"extension","input":{"command":actual,"source":source}}});
        peer.write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        if valid {
            assert!(matches!(w.next().await, Ok(Event::Tool { .. })));
            assert!(
                matches!(w.next().await,Ok(Event::Approval{detail,allow:true,..})
                if detail.contains("future turns") && detail.contains(actual) && detail.contains(source))
            );
        } else {
            assert!(w.next().await.is_err());
        }
    }
}
