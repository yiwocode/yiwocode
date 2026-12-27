//! Render a detached, visible transcript. No original header, identifiers,
//! tool results, command output, image data, system prompts or thinking.
use super::{Reader, Result, RpiError, Scratch, SealedBranch, Value, checked, file, json};
use crate::infrastructure::rpi::live::Error;
use yiwocode_protocol::native::export::{Format, MAX_BYTES};
use zeroize::Zeroizing;

fn visible(rows: &[Value]) -> Result<Zeroizing<Vec<u8>>> {
    let timestamp = rows
        .first()
        .and_then(|r| r["timestamp"].as_str())
        .ok_or(RpiError::State)?;
    let mut bytes = Zeroizing::new(
        serde_json::to_vec(&json!({
            "type":"session","id":"00000000-0000-4000-8000-000000000001","version":3,
            "cwd":"/","timestamp":timestamp
        }))
        .map_err(RpiError::from)?,
    );
    bytes.push(b'\n');
    let mut parent = Value::Null;
    for (index, row) in rows.iter().enumerate() {
        let msg = &row["message"];
        if row["type"] != "message"
            || !(msg["role"] == "user" || msg["role"] == "assistant" && msg["stopReason"] == "stop")
        {
            continue;
        }
        let mut text = Vec::new();
        if let Some(value) = msg["content"].as_str() {
            text.push(json!({"type":"text","text":value}));
        } else {
            for block in msg["content"].as_array().into_iter().flatten() {
                if block["type"] == "text" && block["text"].is_string() {
                    text.push(json!({"type":"text","text":block["text"]}));
                }
            }
        }
        if text.is_empty() {
            continue;
        }
        let mut item = json!({"role":msg["role"],"content":text,"timestamp":msg["timestamp"].as_u64().ok_or(RpiError::Protocol)?});
        if msg["role"] == "assistant" {
            for key in ["provider", "model", "api", "stopReason"] {
                item[key] = msg[key].as_str().ok_or(RpiError::Protocol)?.into();
            }
            let mut usage = json!({});
            for key in ["input", "output", "cacheRead", "cacheWrite", "totalTokens"] {
                usage[key] = msg["usage"][key].as_u64().ok_or(RpiError::Protocol)?.into();
            }
            usage["cost"] = json!({});
            for key in ["input", "output", "cacheRead", "cacheWrite", "total"] {
                usage["cost"][key] = json!(
                    msg["usage"]["cost"][key]
                        .as_f64()
                        .ok_or(RpiError::Protocol)?
                );
            }
            item["usage"] = usage;
        }
        let id = format!("{:08x}", index + 1);
        let row = json!({"type":"message","id":id,"parentId":parent,"message":item,"timestamp":row["timestamp"].as_str().ok_or(RpiError::Protocol)?});
        serde_json::to_writer(&mut *bytes, &row).map_err(RpiError::from)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_BYTES {
            return Err(Error::ExportSize);
        }
        parent = json!(id);
    }
    if parent.is_null() {
        return Err(RpiError::State.into());
    }
    Ok(bytes)
}

// The viewer may append launch settings when it opens the detached file.
// Keep only the validated text records, even when the viewer adds entries.
fn detached(html: &str, data: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let tag = r#"<script id="session-data" type="application/json">"#;
    let (before, rest) = html.split_once(tag).ok_or(RpiError::Protocol)?;
    let (payload, after) = rest.split_once("</script>").ok_or(RpiError::Protocol)?;
    let encoded = Zeroizing::new(
        data_encoding::BASE64
            .decode(payload.as_bytes())
            .map_err(|_| RpiError::Protocol)?,
    );
    let viewer = yiwocode_protocol::checked_json(&encoded).map_err(RpiError::from)?;
    let items = data
        .split(|b| *b == b'\n')
        .filter(|r| !r.is_empty())
        .map(yiwocode_protocol::checked_json)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(RpiError::from)?;
    let (header, entries) = items.split_first().ok_or(RpiError::Protocol)?;
    if viewer["header"] != *header
        || !viewer["entries"]
            .as_array()
            .is_some_and(|v| v.starts_with(entries))
    {
        return Err(RpiError::Protocol.into());
    }
    let leaf = &entries.last().ok_or(RpiError::State)?["id"];
    let clean = Zeroizing::new(
        serde_json::to_vec(
            &json!({"header":header,"entries":entries,"leafId":leaf,"systemPrompt":"","tools":[]}),
        )
        .map_err(RpiError::from)?,
    );
    let payload = Zeroizing::new(data_encoding::BASE64.encode(&clean));
    let (head, body) = before.split_once("<head>").ok_or(RpiError::Protocol)?;
    let policy = r#"<head><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">"#;
    let html = Zeroizing::new(
        format!(
            "{head}{policy}{body}{tag}{}</script>{after}",
            payload.as_str()
        )
        .into_bytes(),
    );
    if html.len() > MAX_BYTES {
        return Err(Error::ExportSize);
    }
    Ok(html)
}

pub(crate) async fn export(source: SealedBranch, format: Format) -> Result<Zeroizing<Vec<u8>>> {
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        let path = file(&source).await?;
        let (_, snapshot) = checked(&source, &path).await?;
        let data = visible(&snapshot.rows)?;
        if format == Format::Jsonl {
            return Ok(data);
        }
        let scratch = Scratch::new(&source)?;
        let input = scratch.0.join("conversation.jsonl");
        let output = scratch.0.join("conversation.html");
        tokio::fs::write(&input, &*data).await?;
        let mut reader = Reader::open(&source, &input).await?;
        let result = reader
            .call(json!({"type":"export_html","outputPath":output}))
            .await?;
        if result["data"]["path"] != output.to_str().ok_or(RpiError::State)? {
            return Err(RpiError::Protocol.into());
        }
        let meta = tokio::fs::symlink_metadata(&output).await?;
        if !meta.is_file() || super::data::redirected(&meta) {
            return Err(RpiError::State.into());
        }
        if meta.len() > MAX_BYTES as u64 {
            return Err(Error::ExportSize);
        }
        let html = Zeroizing::new(tokio::fs::read_to_string(output).await?);
        detached(&html, &data)
    })
    .await?
}

#[test]
fn transcript_omits_internal_content_and_ids() {
    let rows = [
        json!({"type":"message","timestamp":"now","message":{"role":"system","content":"private"}}),
        json!({"type":"message","timestamp":"now","id":"private","message":{"role":"user","timestamp":1,"content":[{"type":"text","text":"visible","extra":"private"},{"type":"image","data":"private"}]}}),
        json!({"type":"message","message":{"role":"bashExecution","output":"private"}}),
        json!({"type":"message","message":{"role":"assistant","stopReason":"toolUse","content":"private"}}),
    ];
    let data = visible(&rows).unwrap();
    let text = std::str::from_utf8(&data).unwrap();
    assert!(text.contains("visible") && !text.contains("private"));
}
