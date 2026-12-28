//! Replay only the native discovery exchange. No host credentials are needed.
use super::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn model(id: &str, default: bool) -> Value {
    json!({
        "id":id, "model":id, "hidden":false, "isDefault":default,
        "defaultReasoningEffort":"high","inputModalities":["text","image","other","image"],
        "supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"high"}],
        "description":"private marker"
    })
}

async fn replay(account: Value, models: Value) -> Probe {
    let (client, mut peer) = tokio::io::duplex(8192);
    let (read, write) = tokio::io::split(client);
    for reply in [
        json!({"id":1,"result":{"userAgent":"yiwocode/0.179.0"}}),
        json!({"method":"account/updated","params":{}}),
        json!({"id":3,"result":models}),
        json!({"id":10,"result":{"config":{}}}),
        json!({"id":2,"result":account}),
    ] {
        peer.write_all(&super::super::line(reply).unwrap())
            .await
            .unwrap();
    }
    peer.shutdown().await.unwrap();
    let result = inspect(&mut None, read, write).await.unwrap();
    let mut sent = BufReader::new(peer).lines();
    for method in [
        "initialize",
        "initialized",
        "account/read",
        "config/read",
        "model/list",
    ] {
        let frame: Value = serde_json::from_str(&sent.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(frame["method"], method);
        if method == "account/read" {
            assert_eq!(frame["params"], json!({"refreshToken":false}));
        }
    }
    assert!(sent.next_line().await.unwrap().is_none());
    result
}

#[tokio::test]
async fn projects_only_visible_models_with_the_default_first_without_starting_a_turn() {
    let mut hidden = model("secret", false);
    hidden["hidden"] = true.into();
    let result = replay(
        json!({"account":{"type":"chatgpt","email":"private marker"},"requiresOpenaiAuth":true}),
        json!({"data":[model("a",false),hidden,model("b",true)],"nextCursor":null}),
    )
    .await;
    assert_eq!(result.status, Status::Ready);
    assert_eq!(result.version.as_deref(), Some("0.179.0"));
    assert_eq!(
        result
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["b", "a"]
    );
    assert_eq!(result.models[0].efforts, ["low", "high"]);
    assert_eq!(result.models[0].default_effort, "high");
    assert_eq!(result.models[0].inputs, ["text", "image"]);
}

#[tokio::test]
async fn signed_out_cannot_expose_even_a_valid_cached_catalog() {
    let result = replay(
        json!({"account":null,"requiresOpenaiAuth":true}),
        json!({"data":[model("a",true)]}),
    )
    .await;
    assert_eq!(result.status, Status::SignedOut);
    assert!(result.models.is_empty());
}

#[test]
fn partial_ambiguous_or_unselectable_catalogs_are_rejected() {
    let mut bad_effort = model("a", true);
    bad_effort["defaultReasoningEffort"] = "unadvertised".into();
    for result in [
        json!({"data":[model("a",true)],"nextCursor":"more"}),
        json!({"data":[model("a",true),model("a",false)]}),
        json!({"data":[model("a",true),model("b",true)]}),
        json!({"data":[model("a",false)]}),
        json!({"data":[model("bad\nname",true)]}),
        json!({"data":[bad_effort]}),
    ] {
        assert!(models(&result).is_err());
    }
}

#[tokio::test]
async fn malformed_or_oversized_records_fail_closed_without_native_diagnostics() {
    let mut oversized = vec![b' '; MAX_FRAME];
    oversized.push(b'\n');
    for input in [
        b"{\"id\":1}".to_vec(),
        b"{\"id\":1,\"id\":2,\"result\":{}}\n".to_vec(),
        b"{\"id\":1,\"method\":\"item/commandExecution/requestApproval\"}\n".to_vec(),
        b"{\"id\":1,\"error\":{\"code\":-1,\"message\":\"private marker\"}}\n".to_vec(),
        b"{\"method\":\"notice\"}\n".repeat(MAX_FRAMES + 1),
        oversized,
    ] {
        let error = inspect(&mut None, input.as_slice(), tokio::io::sink())
            .await
            .unwrap_err();
        assert!(!format!("{error:?} {error}").contains("private marker"));
    }
}

#[tokio::test]
async fn wrong_handshake_identity_stops_before_reading_account() {
    let input = b"{\"id\":1,\"result\":{\"userAgent\":\"other/0.181.0\"}}\n";
    let mut sent = Vec::new();
    let result = inspect(&mut None, input.as_slice(), &mut sent).await;
    assert!(matches!(
        result,
        Err(Error::Protocol(CodexError::Unsupported))
    ));
    assert_eq!(sent.iter().filter(|b| **b == b'\n').count(), 1);
}

#[tokio::test]
async fn native_accounts_and_managed_providers_use_their_own_authentication() {
    for (account, required) in [
        (json!({"type":"apiKey"}), true),
        (json!({"type":"amazonBedrock"}), false),
        (json!({"type":"gcp"}), true),
        (json!({"type":"chatgpt"}), false),
        (Value::Null, false),
    ] {
        let result = replay(
            json!({"account":account,"requiresOpenaiAuth":required}),
            json!({"data":[model("a",true)]}),
        )
        .await;
        assert_eq!(result.status, Status::Ready);
        assert_eq!(result.models.len(), 1);
    }
}

#[test]
fn recipient_tracks_service_and_custom_defaults_without_returning_host_config() {
    let recipient = |port| {
        Recipient::read(&json!({"config":{"model_provider":"local","model":"local-default","model_providers":{"local":{"base_url":format!("http://127.0.0.1:{port}/v1"),"experimental_bearer_token":"private marker"}}}})).unwrap()
    };
    let local = recipient(8101);
    assert_ne!(local.revision, recipient(8102).revision);
    let offered = local
        .apply(models(&json!({"data":[model("test",true)]})).unwrap())
        .unwrap();
    assert_eq!(offered[0].id, "local-default");
    assert_eq!(offered[0].inputs, ["text"]);
    assert!(offered.iter().all(|m| m.service_revision == local.revision));
    assert!(!format!("{offered:?}").contains("private marker"));
}

#[test]
fn missing_environment_credentials_and_gateway_routes_are_distinct() {
    let config = |header: &str, key: Value| json!({"config":{"model_provider":"host","model_providers":{"host":{"base_url":"http://localhost/v1","env_key":key,"http_headers":{"Project":header}}}}});
    let first = Recipient::read(&config("one", Value::Null)).unwrap();
    let second = Recipient::read(&config("two", Value::Null)).unwrap();
    assert_ne!(first.revision, second.revision);
    assert!(Recipient::read(&config("one", json!("UNAVAILABLE"))).is_err());
}
