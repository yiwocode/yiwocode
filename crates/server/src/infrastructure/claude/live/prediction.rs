//! A display-only prediction may precede one final persistence warning.
//! Neither trailer can grant a permission or initiate a new turn.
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

#[derive(Clone, Copy)]
pub(crate) enum WriteLoss {
    Transcript,
    Settings,
    Both,
}

impl WriteLoss {
    fn parse(frame: &Value, session: &str) -> Result<Self> {
        if frame["type"] != "system"
            || frame["subtype"] != "session_writes_lost"
            || frame["session_id"] != session
            || !frame["uuid"].as_str().is_some_and(super::super::uuid)
            || !matches!(frame["error_code"].as_str(), Some("ENOSPC" | "EDQUOT"))
        {
            return Err(Error::Identity);
        }
        let loss = match frame["lost"].as_array().map(Vec::as_slice) {
            Some([one]) if one == "transcript" => Self::Transcript,
            Some([one]) if one == "global_config" => Self::Settings,
            Some([a, b])
                if (a == "transcript" && b == "global_config")
                    || (b == "transcript" && a == "global_config") =>
            {
                Self::Both
            }
            _ => return Err(Error::Identity),
        };
        // A private turn cannot vouch for another session's transcript.
        match (loss, frame.get("transcript_session_ids")) {
            (Self::Settings, None) => Ok(loss),
            (Self::Transcript | Self::Both, Some(ids)) if ids == &super::json!([session]) => {
                Ok(loss)
            }
            _ => Err(Error::Identity),
        }
    }

    pub(crate) fn notice(self) -> super::Event {
        let affected = match self {
            Self::Transcript => "Session history incomplete.",
            Self::Settings => "Global settings not saved.",
            Self::Both => "Session history incomplete.\nGlobal settings not saved.",
        };
        super::Event::Tool {
            // Native tool ordinals start at one. Reserve zero for the final warning.
            ordinal: 0,
            stage: super::ToolStage::FailedSnapshot("Storage full"),
            text: format!(
                "{affected}\nDo not resend. Check prior work.\nAsk the host operator for space\nor a higher storage quota."
            ),
        }
    }
}

impl Live {
    pub(super) async fn read_trailer(&mut self) -> Result<()> {
        let limit = 16384usize
            .checked_sub(self.partial.len())
            .ok_or(ClaudeError::Limit)?;
        (&mut self.output)
            .take(limit as u64)
            .read_until(b'\n', &mut self.partial)
            .await?;
        let bytes = std::mem::take(&mut self.partial);
        let line = bytes.strip_suffix(b"\n").ok_or(Error::Identity)?;
        let frame = yiwocode_protocol::checked_json(line).map_err(ClaudeError::from)?;
        if frame["type"] == "system" {
            self.write_loss = Some(WriteLoss::parse(&frame, &self.rpc.session)?);
            return Ok(());
        }
        if !matches!(self.choice, Some(super::Choice::PromptSuggestions(true)))
            || self.suggestion.is_some()
        {
            return Err(ClaudeError::Protocol.into());
        }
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

#[cfg(unix)]
#[tokio::test]
async fn claude_write_loss_requires_a_bound_warning_and_clean_exit() {
    tokio::time::timeout(std::time::Duration::from_secs(15), check_write_loss_exits())
        .await
        .expect("Claude storage fixtures did not finish");
}

#[cfg(all(test, unix))]
async fn check_write_loss_exits() {
    use super::{Claude, Purpose, supervisor};
    use std::process::{Command, Stdio};
    use tokio::sync::Semaphore;
    static SLOTS: Semaphore = Semaphore::const_new(1);
    let session = "11111111-2222-3333-4444-555555555555";
    let warning = super::json!({"type":"system","subtype":"session_writes_lost","error_code":"ENOSPC","lost":["transcript"],"transcript_session_ids":[session],"session_id":session,"uuid":"11111111-1111-4111-8111-111111111111","extra":"private"});
    for (mode, valid) in [
        ("loss", true),
        ("prediction", true),
        ("duplicate", false),
        ("trailing", false),
        ("exit", false),
        ("foreign", false),
        ("truncated", false),
    ] {
        let mut frames = warning.to_string();
        match mode {
            "prediction" => {
                frames = format!(
                    "{}\n{frames}",
                    super::json!({"type":"prompt_suggestion","session_id":session,"uuid":"22222222-1111-4111-8111-111111111111","suggestion":"private"})
                )
            }
            "duplicate" => frames = format!("{frames}\n{frames}"),
            "trailing" => frames.push_str("\ninvalid"),
            "foreign" => frames = frames.replace(session, "11111111-2222-3333-4444-666666666666"),
            _ => {}
        }
        if mode != "truncated" {
            frames.push('\n');
        }
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                r#"printf '%s' "$1"; exit "$2""#,
                "fixture",
                &frames,
                if mode == "exit" { "1" } else { "0" },
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = supervisor::Owned::launch(command, SLOTS.acquire().await.unwrap())
            .await
            .unwrap();
        let mut rpc = Claude::new(std::num::NonZeroU64::MIN, session, true).unwrap();
        rpc.phase = super::super::Phase::Complete;
        let mut live = Live::attached(
            child,
            rpc,
            ".".into(),
            "fixture",
            Purpose::Conversation { resume: false },
            false,
            None,
        );
        if mode == "prediction" {
            live.choice = Some(super::Choice::PromptSuggestions(true));
        }
        let Err(error) = live.next().await else {
            panic!("Unexpected completion")
        };
        assert_eq!(
            matches!(error, Error::WriteLoss(WriteLoss::Transcript)),
            valid,
            "{mode}: {error}"
        );
        assert!(live.pending.is_empty());
    }
    // The last rejected fixture must release its process slot too.
    drop(SLOTS.acquire().await.unwrap());
}

#[test]
fn claude_write_loss_scopes_only_current_history_and_host_settings() {
    let mut frame = super::json!({"type":"system","subtype":"session_writes_lost","session_id":"here","uuid":"11111111-1111-4111-8111-111111111111","error_code":"EDQUOT","lost":["global_config"]});
    let parse = |frame: &Value| WriteLoss::parse(frame, "here");
    assert!(matches!(parse(&frame), Ok(WriteLoss::Settings)));
    frame["transcript_session_ids"] = super::json!(["here"]);
    assert!(parse(&frame).is_err());
    frame["lost"] = super::json!(["global_config", "transcript"]);
    assert!(matches!(parse(&frame), Ok(WriteLoss::Both)));
    for (key, bad) in [
        ("lost", super::json!([])),
        ("lost", super::json!(["transcript", "transcript"])),
        ("error_code", super::json!("unknown")),
        ("uuid", Value::Null),
        ("transcript_session_ids", super::json!(["here", "other"])),
        ("transcript_session_ids", super::json!(["other"])),
    ] {
        let mut invalid = frame.clone();
        invalid[key] = bad;
        assert!(parse(&invalid).is_err());
    }
}

#[test]
fn claude_storage_warning_marks_the_save_failed_without_suggesting_redelivery() {
    for loss in [WriteLoss::Transcript, WriteLoss::Settings, WriteLoss::Both] {
        let super::Event::Tool {
            stage: super::ToolStage::FailedSnapshot("Storage full"),
            text,
            ..
        } = loss.notice()
        else {
            panic!("Expected a storage failure")
        };
        assert!(text.contains("Do not resend."));
        assert!(!text.contains("retry"));
        assert!(text.lines().all(|line| line.len() <= 32));
    }
}
