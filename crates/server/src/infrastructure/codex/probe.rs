//! Host-only native discovery. No client-supplied directory, executable,
//! environment, launch arguments, login material or thread operations.
pub(super) mod process;
mod recipient;
pub(super) use recipient::Recipient;
#[cfg(test)]
mod tests;

use super::{Codex, CodexError, MAX_FRAME, line};
use crate::domain::native::{Model, Probe, Status, valid_effort, valid_model};
use serde_json::{Value, json};
use std::{io, num::NonZeroU64, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

const MAX_MODELS: usize = 64;
const MAX_FRAMES: usize = 32;
static SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("Codex child failed")]
    Process(#[from] crate::infrastructure::supervisor::Error),
    #[error("Codex approval has no supported refusal")]
    NoRefusal,
    #[error("Codex deadline exceeded")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Codex transport failed")]
    Io(#[from] io::Error),
    #[error("Codex protocol failed")]
    Protocol(#[from] CodexError),
    #[error("Codex worker failed")]
    Worker(#[from] tokio::task::JoinError),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

fn blocked(status: Status, version: Option<String>) -> Probe {
    Probe {
        profile_revision: None,
        status,
        version,
        models: vec![],
    }
}

/// Inspect the server host after authorization. Overload, deadline and
/// ambiguous results are retryable and expose neither diagnostics nor models.
pub(crate) async fn probe() -> Probe {
    let mut version = None;
    match timeout(Duration::from_millis(3800), process::discover(&mut version)).await {
        Ok(Ok(probe)) => probe,
        Ok(Err(Error::Protocol(CodexError::Unsupported))) => blocked(Status::Unsupported, version),
        Ok(Err(_)) | Err(_) => blocked(Status::Unavailable, version),
    }
}

async fn inspect(
    version: &mut Option<String>,
    read: impl AsyncRead + Unpin,
    mut write: impl AsyncWrite + Unpin,
) -> Result<Probe, Error> {
    let mut adapter = Codex::fresh(NonZeroU64::MIN);
    write.write_all(&adapter.initialize()?).await?;
    let mut stream = BufReader::new(read);
    let mut connected = false;
    let mut signed_in = false;
    let mut catalog = None;
    let mut config = None;
    for _ in 0..MAX_FRAMES {
        let mut bytes = Zeroizing::new(Vec::new());
        (&mut stream)
            .take(MAX_FRAME as u64)
            .read_until(b'\n', &mut bytes)
            .await?;
        let body = bytes.strip_suffix(b"\n").ok_or(CodexError::Protocol)?;
        let frame = yiwocode_protocol::checked_json(body).map_err(CodexError::from)?;
        if let Some(method) = frame.get("method") {
            if !method.as_str().is_some_and(super::identifier)
                || ["id", "result", "error"]
                    .iter()
                    .any(|key| frame.get(key).is_some())
            {
                return Err(CodexError::Protocol.into());
            }
            continue;
        }
        if !connected {
            adapter.receive(1, &bytes)?;
            *version = frame["result"]["userAgent"]
                .as_str()
                .and_then(|s| s.split_ascii_whitespace().next())
                .and_then(|s| s.strip_prefix("yiwocode/"))
                .and_then(crate::infrastructure::agent_version::label);
            write.write_all(&adapter.initialized()?).await?;
            // Correlate independent reads by id. Keep configuration inside this process.
            write
                .write_all(&line(
                    json!({"id":2,"method":"account/read","params":{"refreshToken":false}}),
                )?)
                .await?;
            write.write_all(&line(config_request())?).await?;
            let request = json!({
                "id": 3, "method": "model/list",
                "params": {"limit": MAX_MODELS, "includeHidden": false}
            });
            write.write_all(&line(request)?).await?;
            connected = true;
            continue;
        }
        if frame.get("error").is_some() == frame.get("result").is_some() {
            return Err(CodexError::Protocol.into());
        }
        let result = &frame["result"];
        match frame["id"].as_u64() {
            Some(2) if !signed_in => {
                let status = login_status(result)?;
                if status != Status::Ready {
                    return Ok(blocked(status, version.take()));
                }
                signed_in = true;
            }
            // A signed-out server may reject model/list before account/read
            // completes. Preserve the more useful login recovery in that case.
            Some(3) if catalog.is_none() => catalog = Some(models(result)),
            Some(10) if config.is_none() => config = Some(Recipient::read(result)),
            _ => return Err(CodexError::Protocol.into()),
        }
        if signed_in
            && config.is_some()
            && let Some(models) = catalog.take()
        {
            return Ok(Probe {
                profile_revision: None,
                version: version.take(),
                status: Status::Ready,
                models: config.take().ok_or(CodexError::Protocol)??.apply(models?)?,
            });
        }
    }
    Err(CodexError::Limit.into())
}

pub(super) fn config_request() -> Value {
    json!({"id":10,"method":"config/read","params":{"includeLayers":false}})
}

pub(super) fn login_status(result: &Value) -> super::Result<Status> {
    let required = result["requiresOpenaiAuth"]
        .as_bool()
        .ok_or(CodexError::Protocol)?;
    let account = result.get("account").ok_or(CodexError::Protocol)?;
    match account["type"].as_str() {
        Some("chatgpt" | "apiKey" | "amazonBedrock" | "gcp") => Ok(Status::Ready),
        None if account.is_null() && required => Ok(Status::SignedOut),
        None if account.is_null() => Ok(Status::Ready),
        Some(_) => Ok(Status::UnsupportedLogin),
        _ => Err(CodexError::Protocol),
    }
}

fn token(value: &Value, valid: fn(&str) -> bool) -> super::Result<&str> {
    value
        .as_str()
        .filter(|s| valid(s))
        .ok_or(CodexError::Protocol)
}

fn models(result: &Value) -> super::Result<Vec<Model>> {
    let data = result["data"].as_array().ok_or(CodexError::Protocol)?;
    if !result["nextCursor"].is_null() || data.len() > MAX_MODELS {
        return Err(CodexError::Limit);
    }
    let mut models = Vec::new();
    let mut default = None;
    for entry in data {
        if entry["hidden"].as_bool().ok_or(CodexError::Protocol)? {
            continue;
        }
        let id = token(&entry["id"], valid_model)?;
        if entry["model"] != id || models.iter().any(|m: &Model| m.id == id) {
            return Err(CodexError::Protocol);
        }
        if entry["isDefault"].as_bool().ok_or(CodexError::Protocol)?
            && default.replace(models.len()).is_some()
        {
            return Err(CodexError::Protocol);
        }
        let default_effort = token(&entry["defaultReasoningEffort"], valid_effort)?.to_owned();
        let mut efforts = Vec::new();
        for option in entry["supportedReasoningEfforts"]
            .as_array()
            .ok_or(CodexError::Protocol)?
        {
            let effort = token(&option["reasoningEffort"], valid_effort)?.to_owned();
            if efforts.len() == 16 || efforts.contains(&effort) {
                return Err(CodexError::Protocol);
            }
            efforts.push(effort);
        }
        if !efforts.contains(&default_effort) {
            return Err(CodexError::Protocol);
        }
        let raw = entry["inputModalities"]
            .as_array()
            .ok_or(CodexError::Protocol)?;
        let inputs: Vec<_> = ["text", "image", "audio"]
            .into_iter()
            .filter(|kind| raw.iter().any(|value| value.as_str() == Some(*kind)))
            .collect();
        if !inputs.contains(&"text") {
            return Err(CodexError::Unsupported);
        }
        models.push(Model {
            service_revision: None,
            inputs,
            id: id.to_owned(),
            efforts,
            default_effort,
        });
    }
    let index = default.ok_or(CodexError::Protocol)?;
    models[..=index].rotate_right(1);
    Ok(models)
}
