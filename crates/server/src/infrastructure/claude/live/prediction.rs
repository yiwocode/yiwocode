//! One optional prediction follows the result. It is display-only and is
//! never parsed as a command, accepted as user input or automatically sent.
use super::{ClaudeError, Error, Live, Result, Value, results};
use tokio::io::{AsyncBufReadExt, AsyncReadExt};

fn predicted<'a>(frame: &'a Value, session: &str) -> Result<&'a str> {
    if frame["type"] != "prompt_suggestion"
        || frame["session_id"] != session
        || !frame["uuid"].as_str().is_some_and(super::super::uuid)
    {
        return Err(Error::Identity);
    }
    frame["suggestion"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096)
        .ok_or(Error::Identity)
}

impl Live {
    pub(super) async fn read_prediction(&mut self) -> Result<()> {
        let limit = 16384 - self.partial.len();
        (&mut self.output)
            .take(limit as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        if self.partial.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.partial);
        let line = bytes.strip_suffix(b"\n").ok_or(Error::Identity)?;
        let frame = yiwocode_protocol::checked_json(line).map_err(ClaudeError::from)?;
        let text = predicted(&frame, &self.rpc.session)?;
        self.suggestion = Some(format!(
            "Suggested next message · Not sent\n{}",
            results::visible(text, &self.workspace)
        ));
        Ok(())
    }
}

#[test]
fn claude_prediction_is_display_only_and_must_match_the_session() {
    let mut frame = super::json!({"type":"prompt_suggestion","uuid":"11111111-1111-4111-8111-111111111111","session_id":"session","suggestion":"/goal clear"});
    assert_eq!(predicted(&frame, "session").unwrap(), "/goal clear");
    assert!(predicted(&frame, "another").is_err());
    frame["suggestion"] = Value::Null;
    assert!(predicted(&frame, "session").is_err());
}
