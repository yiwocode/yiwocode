use super::*;
use crate::application::login::preflight::{ProjectFile, WorkspaceReader};
use serde_json::json;

struct File(&'static str, &'static str);

fn object(text: &str) -> Object {
    Object::project("same.txt".into(), Zeroizing::new(text.as_bytes().to_vec())).unwrap()
}

impl WorkspaceReader for File {
    fn read(&self, path: &str) -> std::io::Result<ProjectFile> {
        assert_eq!(path, "same.txt");
        Ok(ProjectFile {
            object: object(self.0),
            identity: self.1.into(),
        })
    }
}

fn plan(file: File, binding: &str) -> Plan {
    Plan {
        picker: None,
        reader: Arc::new(file),
        scope: Scope {
            session_choice: false,
            profile_revision: 1,
            provider: Provider::Codex,
            binding: binding.into(),
            root: "atlas".into(),
            identity: "workspace".into(),
            project_revision: 1,
            acl: 1,
            revision: 1,
            model: "example".into(),
            effort: "low".into(),
        },
    }
}

#[tokio::test]
async fn mixed_inputs_pin_the_file_identity_contents_and_binding() {
    let paths = vec![String::from("same.txt")];
    let original = plan(File("remote-marker", "one"), "first");
    for path in [".git/config", "folder/.GIT/hooks/a", "../same.txt"] {
        assert!(original.inspect(vec![path.into()]).await.is_err());
    }
    let refs = original.inspect(paths.clone()).await.unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let id = AttachmentId::decode(key).unwrap();
    let body = serde_json::to_vec(&json!({"type":"turn.start","payload":{"content":[
        {"type":"text","text":"compare"},
        {"type":"file_reference","path":"same.txt","version":HEXLOWER.encode(&refs[0].version)},
        {"type":"file","attachmentId":key}
    ],"overrides":{"reasoning":"medium"}}}))
    .unwrap();
    let act = || action("codex-native", &body).unwrap();
    for current in [
        plan(File("changed", "one"), "first"),
        plan(File("remote-marker", "two"), "first"),
        plan(File("remote-marker", "one"), "next"),
    ] {
        let replaced = current.inspect(paths.clone()).await.unwrap();
        assert!(matches!(act().verify(&replaced), Err(Error::Expired)));
    }
    let Delivery::Message(items) = assemble(
        "codex-native",
        act(),
        refs,
        vec![(id, object("local-marker"))],
    )
    .unwrap() else {
        panic!("expected message")
    };
    let [
        Input::Text(prompt),
        Input::Text(project),
        Input::Text(device),
    ] = items.as_slice()
    else {
        panic!("expected ordered inputs")
    };
    assert_eq!(prompt.as_str(), "compare");
    assert!(project.starts_with("\nProject file") && project.ends_with("remote-marker"));
    assert!(device.starts_with("\nDevice file") && device.ends_with("local-marker"));
    let visible = description(&body).unwrap();
    assert_eq!(
        visible.as_str(),
        "compare\n[Context: 2]\n[Reasoning: medium]"
    );
    assert!(!visible.contains(key));
}

#[test]
fn commands_reject_silent_fallback_duplicates_and_unexpected_overrides() {
    let text = json!({"type":"text","text":"read"});
    let compact = json!({"type":"native_command","name":"compact"});
    let file = json!({"type":"file","attachmentId":"0123456789abcdef0123456789abcdef"});
    for payload in [
        json!({"content":[{"type":"text","text":"  /compact\n"}]}),
        json!({"content":[text,compact]}),
        json!({"content":[file,text]}),
        json!({"content":[text,file,file]}),
        json!({"content":[text,{"type":"file_reference","path":"a"}]}),
        json!({"content":[text],"overrides":{"model":"other","reasoning":"high"}}),
        json!({"content":[compact],"overrides":{"reasoning":"high"}}),
    ] {
        let bytes = serde_json::to_vec(&json!({"payload":payload})).unwrap();
        assert!(action("codex-native", &bytes).is_err());
    }
    let bytes = serde_json::to_vec(&json!({"payload":{"content":[compact]}})).unwrap();
    assert!(matches!(
        action("codex-native", &bytes),
        Ok(Action::Compact)
    ));
}

#[tokio::test]
async fn removed_upload_expires_the_selection_without_losing_the_session() -> sqlx::Result<()> {
    use sqlx::{Connection, Executor};
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    db.execute(
        "CREATE TABLE attachments(session_id,attachment_id,name,media_type,sha256,size,content)",
    )
    .await?;
    let id = AttachmentId::decode("0123456789abcdef0123456789abcdef").unwrap();
    let session = SessionId::from(1);
    assert!(matches!(
        selected_upload(&mut db, session, id).await,
        Err(Error::Expired)
    ));
    db.execute("DROP TABLE attachments").await?;
    assert!(!matches!(
        selected_upload(&mut db, session, id).await,
        Err(Error::Expired)
    ));
    db.close().await
}

#[tokio::test]
async fn line_reference_delivers_only_the_pinned_inclusive_range() {
    let original = plan(File("hidden\r\n中文\r\nthird\nprivate", "one"), "first");
    let paths = vec![String::from("same.txt")];
    let refs = original.inspect(paths.clone()).await.unwrap();
    let version = HEXLOWER.encode(&refs[0].version);
    let selected = |start, end| {
        let body = serde_json::to_vec(&json!({"type":"turn.start","payload":{"content":[
            {"type":"text","text":"explain"},
            {"type":"line_reference","path":"same.txt","version":version,"startLine":start,"endLine":end}
        ]}})).unwrap();
        action("codex-native", &body)
    };
    for (start, end) in [(0, 1), (3, 2), (3, 5)] {
        assert!(selected(start, end).and_then(|a| a.verify(&refs)).is_err());
    }
    let replaced = plan(File("hidden\r\n中文\r\nthird\nprivate", "two"), "first")
        .inspect(paths)
        .await
        .unwrap();
    assert!(matches!(
        selected(2, 3).unwrap().verify(&replaced),
        Err(Error::Expired)
    ));
    let Delivery::Message(items) =
        assemble("codex-native", selected(2, 3).unwrap(), refs, vec![]).unwrap()
    else {
        panic!("expected message")
    };
    let [_, Input::Text(lines)] = items.as_slice() else {
        panic!("expected quoted lines")
    };
    assert!(lines.contains(&version) && lines.contains("same.txt") && lines.contains("2-3"));
    assert!(lines.ends_with("中文\r\nthird\n"));
    assert!(!lines.contains("hidden") && !lines.contains("private"));
    let Delivery::Message(joined) = single_message(Delivery::Message(items)).unwrap() else {
        panic!("expected Claude text")
    };
    assert!(
        matches!(joined.as_slice(), [Input::Text(text)] if text.starts_with("explain\n") && text.ends_with("中文\r\nthird\n") && !text.contains("private"))
    );
    assert!(single_message(Delivery::Compact).is_err());
    assert!(single_message(Delivery::Message(vec![Input::Png(Zeroizing::new(vec![1]))])).is_err());
    assert!(
        single_message(Delivery::Message(vec![Input::Text(Zeroizing::new(
            "x".repeat(65537)
        ))]))
        .is_err()
    );
}

#[tokio::test]
async fn rpi_selection_never_decodes_a_literal_slash() {
    let original = plan(File("sample", "one"), "first");
    for kind in ["file_reference", "line_reference"] {
        let refs = original.inspect(vec!["same.txt".into()]).await.unwrap();
        let mut part =
            json!({"type":kind,"path":"same.txt","version":HEXLOWER.encode(&refs[0].version)});
        if kind == "line_reference" {
            part["startLine"] = json!(1);
            part["endLine"] = json!(1);
        }
        let body = serde_json::to_vec(&json!({"type":"turn.start","payload":{"content":[
            {"type":"text","text":"//literal"},part
        ]}}))
        .unwrap();
        for provider in ["pi-native", "claude-native", "codex-native"] {
            assert!(action(provider, &body).is_ok());
        }
        assert!(matches!(action("rpi-native", &body), Err(Error::Invalid)));
        assert!(matches!(
            assemble("rpi-native", parse(&body).unwrap(), refs, vec![]),
            Err(Error::Invalid)
        ));
    }
}

#[tokio::test]
async fn claude_suggestions_never_authorize_paths_or_replace_project_bytes() {
    use crate::application::login::composer::{Picker, PickerResult};
    struct Results;
    impl Picker for Results {
        fn suggest<'a>(&'a self, _: &'a str) -> PickerResult<'a, Vec<String>> {
            Box::pin(async {
                Ok(
                    [".git/index", ".hidden", "../other", "same.txt", "same.txt"]
                        .map(String::from)
                        .to_vec(),
                )
            })
        }
        fn verify<'a>(&'a self, file: &'a Reference) -> PickerResult<'a, ()> {
            Box::pin(async move {
                if file.file.object.content() == b"original" {
                    Ok(())
                } else {
                    Err(Error::Expired)
                }
            })
        }
    }
    let mut p = plan(File("original", "id"), "binding");
    assert!(matches!(
        p.suggestions("file").await,
        Err(Error::Unsupported)
    ));
    p.scope.provider = Provider::Claude;
    p.picker = Some(Box::new(Results));
    assert_eq!(p.suggestions("file").await.unwrap(), ["same.txt"]);
    assert!(p.native_preview(".hidden".into()).await.is_err());
    assert_eq!(
        p.native_preview("same.txt".into()).await.unwrap()[0]
            .file
            .object
            .content(),
        b"original"
    );
    p.reader = Arc::new(File("changed", "id"));
    assert!(matches!(
        p.native_preview("same.txt".into()).await,
        Err(Error::Expired)
    ));
}

#[test]
fn model_for_turn_is_explicit_and_scoped_to_the_provider() {
    let message = |fields: Value| {
        serde_json::to_vec(&json!({"type":"turn.start","payload":{
        "content":[{"type":"text","text":"hello"}],"overrides":fields}}))
        .unwrap()
    };
    let raw = message(json!({"modelForTurn":"fixture/two","reasoning":"high"}));
    assert!(action("pi-native", &raw).is_ok());
    assert!(description(&raw).unwrap().contains("fixture/two"));
    assert!(action("rpi-native", &raw).is_ok());
    assert!(action("codex-native", &raw).is_ok());
    assert!(
        action(
            "codex-native",
            &message(json!({"modelForTurn":"custom","reasoning":"default"}))
        )
        .is_ok()
    );
    assert!(action("claude-native", &raw).is_err());
    for invalid in [
        json!({"modelForTurn":"fixture/two"}),
        json!({"modelForTurn":"two","reasoning":"medium"}),
        json!({"modelForTurn":"","reasoning":"high"}),
        json!({"modelForTurn":"fixture/two","reasoning":"high","subagent":true}),
    ] {
        assert!(action("pi-native", &message(invalid)).is_err());
    }
}

#[test]
fn prompt_resource_must_match_an_explicit_pi_selection_without_other_inputs() {
    let raw = |text: &str, extra: bool| {
        let mut payload = json!({"content":[{"type":"text","text":text}],"overrides":{"resource":{
            "kind":"template","name":"atlas","revision":"a".repeat(64)}}});
        if extra {
            payload["overrides"]["reasoning"] = json!("high");
        }
        serde_json::to_vec(&json!({"type":"turn.start","payload":payload})).unwrap()
    };
    let text = "/template atlas \"a b\"  蓝\nnext";
    let selected = raw(text, false);
    assert!(action("pi-native", &selected).is_ok());
    assert!(action("rpi-native", &selected).is_ok());
    assert_eq!(description(&selected).unwrap().as_str(), text);
    assert!(action("claude-native", &selected).is_err());
    assert!(action("pi-native", &raw("/skill atlas", false)).is_err());
    assert!(action("pi-native", &raw(text, true)).is_err());
}
