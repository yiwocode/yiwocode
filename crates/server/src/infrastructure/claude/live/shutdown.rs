//! Give Bash time to release its own sandbox mount points. Never attempt
//! host filesystem cleanup from a list of guessed paths. A deadline bounds
//! native shutdown and a forced stop leaves the command outcome unknown.
use super::{
    AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, ClaudeError, Duration, Error, Event, Live,
    MAX_FRAME, Purpose, Result, Stop, io, supervisor, timeout,
};
use tokio::time::Instant;

pub(super) struct Drain {
    deadline: Instant,
    confirmed: bool,
    require_reply: bool,
    replied: bool,
    uncertain: bool,
}

impl Live {
    pub(super) async fn stop_native(&mut self) -> Stop {
        let outstanding = self.rpc.tool.as_ref().filter(|tool| tool.unconfirmed());
        let uncertain = self.history_deadline.is_some()
            || self.purpose == Purpose::Compact
            || matches!(&self.choice,Some(super::Choice::Local(op)) if matches!(op,yiwocode_protocol::native::local::Local::ClearGoal|yiwocode_protocol::native::local::Local::Color(_)|yiwocode_protocol::native::local::Local::Rename(_)))
            || self
                .restore
                .as_ref()
                .is_some_and(super::rewind::Restore::unconfirmed_write)
            || self.proof.is_some()
            || outstanding.is_some();
        if self.job.is_none()
            && !outstanding.is_some_and(|tool| matches!(tool.name.as_str(), "Bash" | "Monitor"))
        {
            self.owner.stop();
            return if uncertain {
                Stop::UnconfirmedWrite
            } else {
                Stop::Interrupted
            };
        }
        let mut requested = false;
        if let Some(bytes) = self.job.as_ref().and_then(super::job::Job::stop)
            && let Some(input) = &mut self.input
        {
            requested = matches!(
                timeout(Duration::from_millis(150), input.write_all(&bytes)).await,
                Ok(Ok(()))
            );
        }
        let require_reply = requested && self.rpc.completed();
        if !require_reply {
            // A pending answer must stop too. A task notification alone does
            // not interrupt an in-flight model call.
            let _ = self.owner.interrupt();
        }
        self.input.take();
        Stop::Native(Drain {
            deadline: Instant::now() + Duration::from_secs(2),
            confirmed: false,
            require_reply,
            replied: false,
            uncertain,
        })
    }

    pub(super) async fn wait_stopped(&mut self) -> Result<Event> {
        if matches!(self.stopped, Some(Stop::VerifyExit)) {
            self.verify_eof().await?;
            drop(self.owner.join().await?);
            if self.goal.reading() {
                self.goal
                    .summary(&self.note.take().ok_or(Error::Identity)?)?;
            }
            return Ok(Event::Completed(None));
        }
        if let Some(Stop::Native(drain)) = &mut self.stopped {
            if Instant::now() >= drain.deadline {
                self.owner.stop();
                self.stopped = Some(Stop::UnconfirmedWrite);
            } else {
                // The scheduler drops pending reads between ticks. Retain
                // the partial line, receipt flags and deadline in Live.
                for _ in 0..16 {
                    let n = (&mut self.output)
                        .take((MAX_FRAME - self.partial.len()) as u64)
                        .read_until(b'\n', &mut self.partial)
                        .await?;
                    if n == 0 && self.partial.is_empty() {
                        drop(self.owner.join().await?);
                        return if !drain.uncertain
                            && drain.confirmed
                            && (!drain.require_reply || drain.replied)
                        {
                            Ok(Event::Interrupted)
                        } else {
                            Err(ClaudeError::State.into())
                        };
                    }
                    let bytes = std::mem::take(&mut self.partial);
                    self.remaining = self
                        .remaining
                        .checked_sub(bytes.len())
                        .ok_or(ClaudeError::Limit)?;
                    let body = bytes.strip_suffix(b"\n").ok_or(ClaudeError::Protocol)?;
                    let frame = yiwocode_protocol::checked_json(body).map_err(ClaudeError::from)?;
                    if self
                        .job
                        .as_ref()
                        .is_some_and(|job| job.stopped(&frame, &self.rpc.session))
                    {
                        drain.uncertain |= drain.confirmed;
                        drain.confirmed = true;
                    }
                    if frame["type"] == "control_response"
                        && frame["response"]["request_id"] == "stop_task"
                    {
                        drain.uncertain |=
                            drain.replied || frame["response"]["subtype"] != "success";
                        drain.replied = true;
                    }
                }
                return std::future::pending().await;
            }
        }
        match self.owner.join().await {
            Err(supervisor::Error::Io(e))
                if e.kind() == io::ErrorKind::Interrupted
                    && matches!(self.stopped, Some(Stop::Interrupted)) =>
            {
                Ok(Event::Interrupted)
            }
            Err(e) => Err(e.into()),
            Ok(_) => Err(Error::Identity),
        }
    }
}

// Terminal events in this queue are produced only after EOF and a checked
// join. A late stop cannot join the worker again or undo an observed effect.
// Keep the outcome and close open tool rows without publishing queued data.
pub(super) fn stop_after_exit(pending: &mut super::VecDeque<Event>) -> bool {
    use super::ToolStage;
    if !matches!(pending.back(), Some(Event::Completed(_) | Event::Failed)) {
        return false;
    }
    pending.retain_mut(|event| match event {
        Event::Tool {
            stage: ToolStage::Completed(None) | ToolStage::Failed,
            text,
            ..
        } => {
            text.clear();
            true
        }
        Event::Completed(_) | Event::Failed => true,
        _ => false,
    });
    true
}

#[test]
fn claude_late_stop_preserves_checked_exit_without_rejoining_or_publishing_results() {
    use super::{ToolStage, VecDeque};
    // Restore and direct calls can be interrupted just after Resolved.
    for success in [false, true] {
        let mut pending = VecDeque::from([
            Event::Resolved(1),
            Event::Tool {
                ordinal: 1,
                stage: if success {
                    ToolStage::Completed(None)
                } else {
                    ToolStage::Failed
                },
                text: "private result".into(),
            },
            if success {
                Event::Completed(None)
            } else {
                Event::Failed
            },
        ]);
        assert!(matches!(pending.pop_front(), Some(Event::Resolved(1))));
        assert!(stop_after_exit(&mut pending));
        assert!(matches!(pending.pop_front(),Some(Event::Tool { text,.. }) if text.is_empty()));
        assert!(stop_after_exit(&mut pending));
        assert!(matches!(
            (success, pending.pop_front()),
            (true, Some(Event::Completed(None))) | (false, Some(Event::Failed))
        ));
    }
    // Budget exhaustion leaves only Failed after its cost notice.
    let mut pending = VecDeque::from([Event::Failed]);
    assert!(stop_after_exit(&mut pending));
    assert!(matches!(pending.pop_front(), Some(Event::Failed)));
    pending.push_back(Event::Resolved(1));
    assert!(!stop_after_exit(&mut pending));
}

#[cfg(unix)]
#[tokio::test]
async fn claude_stop_after_result_before_eof_checks_exit_without_publishing_buffers() {
    use std::process::{Command, Stdio};
    use tokio::sync::Semaphore;
    static SLOTS: Semaphore = Semaphore::const_new(1);
    // Closing stdin releases the peer only after the stop decision.
    for (kind, script) in [
        ("suggest", "read line || exit 0"),
        ("recap", "read line || exit 0"),
        ("structured", "read line || exit 0"),
        ("trailing", "read line || echo unexpected"),
        ("bad-exit", "read line || exit 1"),
    ] {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = supervisor::Owned::launch(command, SLOTS.try_acquire().unwrap())
            .await
            .unwrap();
        let mut rpc = super::Claude::new(
            std::num::NonZeroU64::MIN,
            "11111111-2222-3333-4444-555555555555",
            true,
        )
        .unwrap();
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
        live.turn = "turn".into();
        match kind {
            "suggest" => {
                live.choice = Some(super::Choice::PromptSuggestions(true));
                live.suggestion = Some("private suggestion".into());
            }
            "recap" => live.note = super::local::Stage::Done("private recap".into()),
            _ => live.rpc.structured = Some(super::Zeroizing::new("private output".into())),
        }
        live.interrupt("turn").await.unwrap();
        let result = timeout(Duration::from_secs(3), live.next()).await.unwrap();
        if matches!(kind, "bad-exit" | "trailing") {
            assert!(result.is_err());
        } else {
            assert!(matches!(result, Ok(Event::Completed(None))), "{kind}");
            assert!(live.pending.is_empty());
        }
        drop(live);
        let slot = timeout(Duration::from_secs(3), SLOTS.acquire())
            .await
            .unwrap()
            .unwrap();
        drop(slot);
    }
}
