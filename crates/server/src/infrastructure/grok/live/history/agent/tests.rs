//! Disposable native history. No live agent, login, or production store.
use super::*;
use serde_json::json;
use std::fs;

const ID: &str = "01000000-0000-4000-8000-000000000001";
const TURN: &str = "01000000-0000-4000-8000-000000000002";
const REQUEST: &str = "01000000-0000-4000-8000-000000000003";

async fn append(db: &mut sqlx::SqliteConnection, value: &[u8]) -> String {
    let digest = hash(value);
    sqlx::query("INSERT INTO cursorDiskKV VALUES(?,?)")
        .bind(format!("agentKv:blob:{digest}"))
        .bind(value)
        .execute(db)
        .await
        .unwrap();
    digest
}

fn message_refs(messages: &[&[u8]]) -> Vec<u8> {
    let mut root = vec![];
    for message in messages {
        root.extend([0x0a, 32]);
        root.extend(Sha256::digest(message));
    }
    root
}

#[test]
fn root_needs_complete_ordered_message_references() {
    let root = message_refs(&[b"query", b"response"]);
    assert_eq!(
        message_order(&root).unwrap(),
        [hash(b"query"), hash(b"response")]
    );
    assert!(message_order(&root[..65]).is_err());
    assert!(message_order(&[0x0a, 31]).is_err());
    assert!(message_order(b"other").is_err());
}

async fn checkpoint(db: &mut sqlx::SqliteConnection, dir: &Path, digest: &str) {
    let meta = json!({"sessionId":ID,"origin":"host-native","isArchived":false,"workspacePaths":["/work"],"latestRootBlobIdHex":digest});
    fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
    sqlx::query("INSERT OR REPLACE INTO ItemTable VALUES('agentHost:sessionManifest',?)")
        .bind(meta.to_string())
        .execute(db)
        .await
        .unwrap();
}

#[tokio::test]
async fn exact_session_turn_and_checked_compaction() {
    use sqlx::Executor;
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../build/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("grok-host-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut db = SqliteConnectOptions::new()
        .filename(dir.join("session.sqlite"))
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    db.execute(
        "CREATE TABLE ItemTable(key TEXT PRIMARY KEY,value BLOB);
        CREATE TABLE cursorDiskKV(key TEXT PRIMARY KEY,value BLOB);
        INSERT INTO ItemTable VALUES('agentHost:turnModel','{\"modelId\":\"fixture\"}');",
    )
    .await
    .unwrap();
    fs::write(dir.join("grok-session-model"), "fixture").unwrap();
    fs::write(dir.join("grok-session-effort"), "fixture\nhigh").unwrap();
    fs::write(dir.join("grok-session-tally"), r#"{"compactions":0}"#).unwrap();
    let mut usage = json!({"sessionId":ID,"turns":[{"turnNumber":1,"turnId":TURN,"modelCalls":1,"primaryModelId":"fixture","modelUsage":{"fixture":{}}}]});
    fs::write(dir.join("usage.json"), usage.to_string()).unwrap();
    let user = json!({"role":"user","content":[{"type":"text","text":"<system_reminder>\nPlan mode is active.\n</system_reminder>"},{"type":"text","text":"<timestamp>now</timestamp>\n<user_query>\nquestion\n</user_query>"}],"providerOptions":{"cursor":{"requestId":TURN}}});
    // Deliberately store the answer first. Only the checked manifest
    // determines the order of the conversation.
    let answer = br#"{"role":"assistant","content":[{"type":"text","text":"answer"}]}"#;
    let prompt = user.to_string();
    append(&mut db, answer).await;
    append(&mut db, prompt.as_bytes()).await;
    let mut manifest = message_refs(&[prompt.as_bytes(), answer]);
    manifest.extend(format!("{TURN} {REQUEST}").as_bytes());
    let digest = append(&mut db, &manifest).await;
    checkpoint(&mut db, &dir, &digest).await;
    let location = Location {
        dir: Claim::acquire(dir.clone()).unwrap(),
        cwd: "/work".into(),
        id: ID.into(),
    };
    let (location, prior) = tokio::task::spawn_blocking(move || {
        let mut c = Completion {
            request: REQUEST,
            prompt: "question",
            reply: "answer",
            model: "fixture",
            effort: "high",
            calls: &[],
        };
        let prior = location.snapshot(None, Some(&c)).unwrap();
        assert_eq!(prior.digest, location.snapshot(None, None).unwrap().digest);
        c.request = ID;
        assert!(location.snapshot(None, Some(&c)).is_err());
        c.request = REQUEST;
        c.reply = "changed";
        assert!(location.snapshot(None, Some(&c)).is_err());
        c.reply = "answer";
        c.prompt = "changed";
        assert!(location.snapshot(None, Some(&c)).is_err());
        assert!(location.snapshot(Some(&prior), None).is_err());
        (location, prior)
    })
    .await
    .unwrap();
    let wrong = append(&mut db, &message_refs(&[prompt.as_bytes(), b"unwritten"])).await;
    checkpoint(&mut db, &dir, &wrong).await;
    let location = tokio::task::spawn_blocking(move || {
        assert!(location.snapshot(None, None).is_err());
        location
    })
    .await
    .unwrap();
    let next = "01000000-0000-4000-8000-000000000004";
    usage["turns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"turnNumber":2,"turnId":next,"modelCalls":0}));
    fs::write(dir.join("usage.json"), usage.to_string()).unwrap();
    fs::write(dir.join("grok-compactions"), format!("{next}\n")).unwrap();
    fs::write(dir.join("grok-session-tally"), r#"{"compactions":1}"#).unwrap();
    let summary =
        br#"{"role":"user","content":"short","providerOptions":{"cursor":{"isSummary":true}}}"#;
    append(&mut db, summary).await;
    let root = append(&mut db, &message_refs(&[summary])).await;
    checkpoint(&mut db, &dir, &root).await;
    let (location, prior) = tokio::task::spawn_blocking(move || {
        let next = location.snapshot(Some(&prior), None).unwrap();
        assert_ne!(prior.digest, next.digest);
        assert!(prior.plan && next.plan);
        let reopened = location.snapshot(None, None).unwrap();
        assert_eq!(next.digest, reopened.digest);
        let mut history = super::super::History {
            path: Claim::acquire(location.dir.0.join("chat_history.jsonl")).unwrap(),
            host: Location::testing(location.dir.0.join("unused")),
            source: None,
            prior: None,
            owner: String::new(),
            compact: None,
            selected: false,
            snapshot: Some(reopened),
        };
        // Discovery, ordinary dispatch and explicit selection consult
        // the same reopened restriction even without a live parent.
        assert!(history.plan().unwrap());
        assert!(history.host_plan());
        assert!(history.select().is_err());
        (location, prior)
    })
    .await
    .unwrap();
    append(
        &mut db,
        br#"{"role":"user","content":[{"type":"text","text":"extra"}]}"#,
    )
    .await;
    db.close().await.unwrap();
    tokio::task::spawn_blocking(move || {
        assert!(location.snapshot(Some(&prior), None).is_err());
        let mut changed = location;
        changed.cwd = "/other".into();
        assert!(changed.snapshot(None, None).is_err());
    })
    .await
    .unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn projected_catalog_preserves_the_complete_discovery_result() {
    let raw = r#"{"mode":"catalog","namespaces":[{"namespace":"private","namespaceDescription":"local","tools":[{"tool":"Lookup","description":"Find"}]}]}"#;
    let stream = r#"{
  "results": [
    {
      "server": "private",
      "tools": [
        {
          "tool_name": "Lookup",
          "description": "Find"
        }
      ]
    }
  ]
}"#;
    let digest: [u8; 32] = Sha256::digest(stream).into();
    assert_eq!(catalog(raw).unwrap(), digest);
    for word in ["private", "Find", "Lookup"] {
        assert_ne!(catalog(&raw.replace(word, "different")).unwrap(), digest);
    }
    assert!(catalog(&raw.replace("catalog", "search")).is_err());
    assert!(catalog(&raw.replace("description", "unknown")).is_err());
    assert!(catalog(&raw.replace("local\"", "local\",\"extra\":true")).is_err());
}

#[test]
fn grep_binds_search_options_and_the_workspace_result() {
    let args = json!({"glob":"sum.py","pattern":"return","output_mode":"count"});
    let mut input = json!({"glob":"sum.py","pattern":"return","output_mode":"count","-i":false,"offset":0,"multiline":false});
    assert!(grep_args(&args, &input));
    for (name, other) in [
        ("glob", json!("*.py")),
        ("pattern", json!("other")),
        ("output_mode", json!("content")),
        ("-i", json!(true)),
        ("offset", json!(1)),
        ("path", json!("/other")),
    ] {
        let mut changed = input.clone();
        changed[name] = other;
        assert!(!grep_args(&args, &changed));
    }
    input.as_object_mut().unwrap().remove("glob");
    assert!(!grep_args(&args, &input));
    let output = "<workspace_result workspace_path=\"/work\">\n./sum.py:1\n</workspace_result>";
    let expected: [u8; 32] = Sha256::digest("./sum.py:1").into();
    assert_eq!(grep_result(output, "/work").unwrap(), expected);
    assert!(grep_result(output, "/other").is_err());
    assert!(grep_result(&format!("{output}extra"), "/work").is_err());
    assert_ne!(
        grep_result(&output.replace(":1", ":2"), "/work").unwrap(),
        expected
    );
}
