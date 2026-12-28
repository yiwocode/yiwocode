//! Exercise the same setup input and rendering paths without creating a session.
use super::*;
use crossterm::event::{KeyEvent, KeyModifiers};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn setup(agent: Agent) -> Setup {
    let data = Catalog::decode(
        &serde_json::to_vec(&json!({
            "host":"local", "root":"project", "workspaceId":"ws", "git":true,
            "canManage":false, "status":"ready", "profiles":[],
            "models":[{"id":"local/demo-1", "serviceRevision":if agent==Agent::Pi {Some(3)} else {None}, "inputs":["text"], "efforts":["off"], "defaultEffort":"off"}]
        })).unwrap(),
        "ws",
        agent,
    ).unwrap();
    let choice = data.default_profile(agent);
    Setup {
        service: "local".into(),
        project: serde_json::from_value(json!({
            "id":"project", "name":"示例", "workspaceId":"ws", "revision":1, "aclRevision":1
        }))
        .unwrap(),
        workspace: Workspace {
            id: "ws".into(),
            default: true,
            execute: true,
            git_write: true,
            writable_overlap: false,
            busy: None,
            branch: None,
            expected_oid: None,
        },
        agent,
        data,
        selected: if agent == Agent::Rpi {
            choice.clone()
        } else {
            None
        },
        choice,
        view: View::Session,
        choosing: false,
        message: String::new(),
        title: title::Title::default(),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn agy_rechecks_keep_the_requested_role_until_an_explicit_change() {
    use yiwocode_protocol::native::host::AgyAgent;
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    let fresh = || {
        let mut form = setup(Agent::Rpi);
        form.agent = Agent::Agy;
        form.data = Catalog::decode(&serde_json::to_vec(&json!({
            "host":"test","root":"sample","workspaceId":"ws","git":true,"canManage":false,"status":"ready","profiles":[],
            "models":[{"id":"variant-low","inputs":["text"],"efforts":["default","low"],"defaultEffort":"low"}]
        })).unwrap(), "ws", Agent::Agy).unwrap();
        form
    };
    let mut original = fresh().data.default_profile(Agent::Agy).unwrap();
    original.revision = 4503599627370512;
    let mut empty = fresh();
    empty.restore_agy(&original);
    assert!(empty.verified().is_none());
    let mut changed = fresh();
    changed.data.agy_agents.push(AgyAgent {
        name: "other".into(),
        revision: 4503599627370513,
    });
    changed.restore_agy(empty.choice.as_ref().unwrap());
    assert!(changed.verified().is_none());
    let mut recovered = fresh();
    recovered.data.agy_agents.push(AgyAgent {
        name: "reader".into(),
        revision: original.revision as i64,
    });
    recovered.restore_agy(changed.choice.as_ref().unwrap());
    assert!(recovered.verified() == Some(&original));
    recovered.stale("Creation uncertain");
    recovered
        .input(&wire, "", &press(Key::Char('d')), true)
        .await
        .unwrap();
    assert!(recovered.verified().is_none());
    assert!(
        changed
            .input(&wire, "", &press(Key::Char('d')), true)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(changed.verified().unwrap().revision, 0);
}

#[test]
fn pi_setup_accepts_a_missing_version() {
    let form = setup(Agent::Pi);
    assert!(form.data.version.is_none());
    assert!(form.choice.is_some());
}

fn compact() -> Frame {
    Frame {
        width: 77,
        height: 20,
        title: String::new(),
        rows: vec![],
        keys: String::new(),
    }
}

fn press(code: Key) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

#[tokio::test(flavor = "current_thread")]
async fn session_title_is_optional_and_cancellable() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    for agent in [Agent::Codex, Agent::Rpi] {
        let mut form = setup(agent);
        let mut frame = compact();
        assert!(form.render(&mut frame));
        assert_eq!(form.verified().is_some(), agent == Agent::Rpi);
        assert!(frame.rows.iter().any(|row| row.contains("[n]")));
        assert!(
            form.title
                .for_creation(&form.project.name)
                .starts_with("示例 · ")
        );
        assert!(
            form.title
                .for_creation(&form.project.name)
                .ends_with(" UTC")
        );
        assert!(
            form.input(&wire, "", &Event::Paste("n\r".into()), true)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!form.title.editing());
        for event in [
            press(Key::Char('n')),
            press(Key::Char('q')),
            Event::Paste(" 缓存".into()),
            Event::Paste("\r\nc".into()),
            Event::Paste("\u{202e}spoof".into()),
            press(Key::Enter),
            press(Key::Char('n')),
            press(Key::Backspace),
            press(Key::Esc),
        ] {
            let ready = form.render(&mut compact());
            assert_eq!(ready, !form.title.editing());
            assert!(
                form.input(&wire, "", &event, ready)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let mut frame = compact();
        assert!(form.render(&mut frame));
        assert_eq!(form.verified().is_some(), agent == Agent::Rpi);
        assert_eq!(form.title.for_creation(&form.project.name), "q 缓存");
        assert!(frame.rows.iter().any(|row| row.ends_with("q 缓存")));
    }
}

#[test]
fn long_titles_keep_the_caret_visible_and_reject_excess_input_atomically() {
    let mut form = setup(Agent::Rpi);
    form.title.start();
    let prefix = "界".repeat(126);
    form.title.input(&Event::Paste(format!("{prefix}e\u{301}")));
    form.title.input(&Event::Paste("extra".into()));
    for (width, height) in [(77, 20), (117, 32), (35, 8)] {
        let mut frame = compact();
        frame.width = width;
        frame.height = height;
        assert!(!form.render(&mut frame));
        assert!(frame.rows.len() <= height);
        assert!(frame.rows.iter().all(|line| line.width() <= width));
        assert!(frame.rows.concat().ends_with("e\u{301}_"));
    }
    form.title.input(&press(Key::Backspace));
    form.title.input(&press(Key::Enter));
    assert_eq!(form.title.for_creation("demo"), prefix);
    let mut frame = compact();
    assert!(form.render(&mut frame));
    assert!(
        frame
            .rows
            .iter()
            .any(|line| line.contains("[n]") && line.ends_with('…'))
    );
}

#[test]
fn clearing_an_explicit_title_restores_the_default() {
    let mut title = title::Title::default();
    title.start();
    title.input(&Event::Paste("  新   ".into()));
    title.input(&press(Key::Enter));
    assert_eq!(title.for_creation("project"), "新");
    title.start();
    title.input(&press(Key::Backspace));
    title.input(&Event::Paste(" ".into()));
    title.input(&press(Key::Enter));
    let automatic = title.for_creation(&"界".repeat(128));
    assert!(automatic.starts_with(&"界".repeat(100)));
    assert!(automatic.ends_with(" UTC"));
    assert!(automatic.chars().count() <= 128);
}

#[test]
fn claude_catalog_binds_the_displayed_text_model() {
    let mut data = serde_json::json!({"host":"host","root":"sample","workspaceId":"ws","git":true,
        "canManage":false,"version":"1.0.0-dev","status":"ready","profiles":[],
        "models":[{"id":"claude-sonnet-4-6","inputs":["text"],"efforts":["default"],"defaultEffort":"default"}]});
    let decode = |value: &serde_json::Value| {
        super::Catalog::decode(
            &serde_json::to_vec(value).unwrap(),
            "ws",
            super::Agent::Claude,
        )
    };
    assert!(decode(&data).is_ok());
    data["models"][0]["id"] = serde_json::json!("deepseek-v4.1-flash-1214");
    data["models"][0]["efforts"] =
        serde_json::json!(["default", "low", "medium", "high", "xhigh", "max"]);
    assert!(decode(&data).is_ok());
    data["models"][0]["efforts"] = serde_json::json!(["default", "unknown"]);
    assert!(decode(&data).is_err());
    data["models"][0]["efforts"] = serde_json::json!(["default"]);
    assert!(decode(&data).is_ok());
    for id in ["glm-5.4", "next/model:1"] {
        data["models"][0]["id"] = serde_json::json!(id);
        assert!(decode(&data).is_ok());
    }
    data["models"][0]["id"] = serde_json::json!("--option");
    assert!(decode(&data).is_err());
    data["models"] = serde_json::json!([]);
    data["status"] = serde_json::json!("signedOut");
    assert!(decode(&data).is_ok());
}

#[tokio::test(flavor = "current_thread")]
async fn choosing_a_fixed_profile_does_not_create_a_session() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    let mut form = setup(Agent::Rpi);
    form.choosing = true;
    for code in [Key::Char('c'), Key::Enter] {
        let mut frame = compact();
        assert!(form.render(&mut frame));
        assert!(!form.can_name_session());
        assert!(
            form.input(&wire, "", &press(code), true)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(form.can_name_session());
    assert!(form.verified().is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn profile_picker_help_matches_recovery_actions() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    for default in [true, false] {
        let mut form = setup(Agent::Codex);
        form.workspace.default = default;
        form.choosing = true;
        for (status, view) in [
            (Status::Unavailable, View::Session),
            (Status::Ready, View::Stale),
        ] {
            form.data.status = status;
            form.view = view;
            let mut frame = compact();
            assert!(!form.render(&mut frame));
            assert!(frame.keys.contains("r recheck"));
            assert!(
                frame
                    .rows
                    .iter()
                    .any(|row| row.contains("p RPi") && row.contains("b Grok"))
            );
            assert!(frame.keys.contains("Esc back"), "{}", frame.keys);
            for key in ['f', 'h', 't'] {
                assert!(!frame.keys.contains(&format!(" {key} ")));
                assert!(
                    form.input(&wire, "", &press(Key::Char(key)), false)
                        .await
                        .unwrap()
                        .is_none()
                );
            }
            assert!(matches!(
                form.input(&wire, "", &press(Key::Esc), false)
                    .await
                    .unwrap(),
                Some(Action::Projects)
            ));
        }
        form.choice = None;
        form.view = View::Reselect;
        let mut frame = compact();
        assert!(!form.render(&mut frame));
        assert!(frame.keys.contains("Esc back"));
        assert!(frame.keys.contains("j/k choose again"));
        assert!(
            form.input(&wire, "", &press(Key::Char('j')), false)
                .await
                .unwrap()
                .is_none()
        );
        assert!(form.choice.is_some());
    }
    let mut form = setup(Agent::Rpi);
    form.choosing = true;
    let mut frame = compact();
    frame.height = 7;
    assert!(!form.render(&mut frame));
    assert!(frame.keys.contains("Enlarge terminal"));
    assert!(
        form.input(&wire, "", &press(Key::Enter), false)
            .await
            .unwrap()
            .is_none()
    );
    assert!(form.choosing);
}

#[test]
fn grok_shortcut_preserves_project_actions_in_compact_setup() {
    for width in [77, 87, 117] {
        for status in [Status::Ready, Status::SignedOut] {
            let mut form = setup(Agent::Codex);
            form.data.status = status;
            let mut frame = compact();
            frame.width = width;
            form.render(&mut frame);
            assert!(frame.rows.len() <= frame.height);
            let shortcuts = frame
                .rows
                .iter()
                .chain([&frame.keys])
                .filter(|line| line.contains("b Grok") || line.contains("f fixtures"))
                .collect::<Vec<_>>();
            assert_eq!(shortcuts.len(), 2);
            assert!(shortcuts.iter().all(|row| row.width() <= width));
            assert!(shortcuts.iter().any(|row| row.contains("h histories")));
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn pi_cycles_verified_models_and_only_their_own_levels() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    let mut form = setup(Agent::Rpi);
    form.agent = Agent::Pi;
    let mut input = json!({
        "host":"local", "root":"project", "workspaceId":"ws", "git":true,
        "canManage":false, "status":"ready","version":null,"profiles":[],
        "models":[{"id":"local/demo-1", "serviceRevision":3, "inputs":["text"], "efforts":["off"], "defaultEffort":"off"},
        {"id":"local/org/model:2", "serviceRevision":4, "inputs":["text","image"], "efforts":["low","high"], "defaultEffort":"low"}]
    });
    let decode = |raw: &serde_json::Value| {
        Catalog::decode(&serde_json::to_vec(raw).unwrap(), "ws", Agent::Pi)
    };
    for version in [json!(null), json!("0.1"), json!("99.1-beta")] {
        input["version"] = version;
        form.data = decode(&input).unwrap();
    }
    form.choice = form.data.default_profile(Agent::Pi);
    form.selected = form.choice.clone();
    for (key, model, level) in [
        (Key::Char('m'), "local/org/model:2", "low"),
        (Key::Char(']'), "local/org/model:2", "high"),
        (Key::Left, "local/demo-1", "off"),
    ] {
        form.input(&wire, "", &press(key), true).await.unwrap();
        let row = form.verified().unwrap();
        assert_eq!((&*row.model, &*row.effort), (model, level));
    }
    input["models"][1]["efforts"][1] = json!("-bad");
    assert!(decode(&input).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn agy_agent_is_a_session_choice_and_cannot_disappear_silently() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    let mut form = setup(Agent::Rpi);
    form.agent = Agent::Agy;
    let input = json!({
        "host":"local", "root":"project", "workspaceId":"ws", "git":true,
        "canManage":false, "status":"ready","profiles":[],
        "agyAgents":[{"name":"atlas-reader","revision":4503599627370508_i64}],
        "models":[{"id":"sample-low", "inputs":["text"], "efforts":["default","low"], "defaultEffort":"default"}]
    });
    form.data = Catalog::decode(&serde_json::to_vec(&input).unwrap(), "ws", Agent::Agy).unwrap();
    form.choice = form.data.default_profile(Agent::Agy);
    form.selected = form.choice.clone();
    assert_eq!(form.verified().unwrap().revision, 0);
    for key in ['a', ']'] {
        form.input(&wire, "", &press(Key::Char(key)), true)
            .await
            .unwrap();
    }
    let selected = form.verified().unwrap();
    assert_eq!(selected.revision, 4503599627370508);
    assert_eq!(selected.effort, "low");
    form.data.agy_agents.clear();
    assert!(form.verified().is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn grok_cycles_only_efforts_for_the_selected_model() {
    let target =
        crate::Target::new("local", "http://127.0.0.1:1", &"a".repeat(32), "admin").unwrap();
    let wire = Wire::new(&target);
    let mut form = setup(Agent::Rpi);
    form.agent = Agent::Grok;
    let input = json!({
        "host":"local", "root":"project", "workspaceId":"ws", "git":true,
        "canManage":false, "status":"ready","profiles":[],
        "models":[{"id":"one", "inputs":["text"], "efforts":["default","high","low"], "defaultEffort":"default"},
                  {"id":"two", "inputs":["text"], "efforts":["default"], "defaultEffort":"default"}]
    });
    form.data = Catalog::decode(&serde_json::to_vec(&input).unwrap(), "ws", Agent::Grok).unwrap();
    form.choice = form.data.default_profile(Agent::Grok);
    form.selected = form.choice.clone();
    let mut frame = compact();
    assert!(form.render(&mut frame));
    let risk = frame
        .rows
        .iter()
        .find(|row| row.contains("/status"))
        .unwrap();
    assert!(risk.contains(tr("network", "网络")));
    assert!(risk.width() <= frame.width);
    for (key, model, level) in [
        (Key::Char('['), "one", "low"),
        (Key::Char(']'), "one", "default"),
        (Key::Char(']'), "one", "high"),
        (Key::Right, "two", "default"),
    ] {
        form.input(&wire, "", &press(key), true).await.unwrap();
        let row = form.verified().unwrap();
        assert_eq!((&*row.model, &*row.effort), (model, level));
    }
}
