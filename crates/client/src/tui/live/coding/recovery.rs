//! Keep the original draft through uncertain admission and pre-dispatch
//! cancellation. Receipt checks and local disposition never submit a request.
use super::{Error, Focus, Lookup, Readback, Room, Wire, composer::Panel, enabled, rpi, tr};
use crate::{
    connections::{SessionDrafts, SubmittedDraft},
    inputs::composer::{Context, Item},
    turns::Outcome,
};

impl crate::connections::UncertainTurn {
    pub(super) fn observed(&self, receipt: Readback) -> Result<Option<Outcome>, Error> {
        let outcome = match receipt {
            Readback::Turn(o) => o,
            Readback::Control(mut o, status) => {
                o.state = match status.as_str() {
                    "unknown" | "closed" => "unknown",
                    "cancelled" if o.operation != "queue.cancel" => "interrupted",
                    "failed" => "failed",
                    _ => "accepted",
                };
                o
            }
            Readback::Handoff(_) => return Err(Error::Protocol),
        };
        let matches = outcome.revision == self.revision + 1
            && match &self.control {
                None => outcome.operation == "turn.start",
                Some((operation, target)) => {
                    outcome.operation == *operation
                        && target.as_ref().is_none_or(|id| *id == outcome.turn)
                }
            };
        if !matches {
            return Err(Error::Protocol);
        }
        Ok((outcome.state != "unknown").then_some(outcome))
    }
}

impl Room {
    fn drafts(&mut self) -> &mut SessionDrafts {
        let state = self.replay.snapshot();
        self.position.drafts.get_or_insert_with(|| {
            Box::new(SessionDrafts {
                epoch: state.epoch.as_str().into(),
                binding: state.binding.binding_id.as_str().into(),
                submitted: None,
                saved: Default::default(),
            })
        })
    }

    pub(super) fn take_message(&mut self) -> (String, Context) {
        self.position.caret = None;
        (
            std::mem::take(&mut self.draft),
            std::mem::take(&mut self.position.context),
        )
    }

    pub(super) fn record_submission(
        &mut self,
        outcome: Outcome,
        request: String,
        (text, context): (String, Context),
    ) {
        if outcome.attempt.is_some() {
            return;
        }
        let submitted = SubmittedDraft {
            turn: outcome.turn,
            request,
            text,
            context,
        };
        match outcome.state {
            "accepted" => self.drafts().submitted = Some(submitted),
            "failed" | "interrupted" => self.restore_unsent(submitted),
            _ => (),
        }
    }

    fn restore_unsent(&mut self, submitted: SubmittedDraft) {
        if self.draft.is_empty()
            && !self.position.context.active()
            && !matches!(self.coding.focus, Focus::Composer(_))
        {
            self.draft = submitted.text;
            self.position.context = submitted.context;
            self.position.caret = None;
        } else {
            self.drafts()
                .saved
                .push_front((submitted.text, submitted.context));
        }
        self.notice = if super::acp(self.snapshot()) {
            tr("Not sent. Check the ACP peer on the host. Start a new private session.","未发送。请检查主机上的 ACP 对端并新建私有会话。")
        } else if super::agy(self.snapshot()) {
            tr(
                "Not sent to AGY. Check host access. Start a new session after a restart.",
                "未发送给 AGY。请检查主机登录，服务重启后请新建会话。",
            )
        } else if super::claude(self.snapshot()) {
            tr(
                "Claude Code did not receive your message. Check host access. After a restart, create a new session.",
                "Claude Code 未收到消息。请检查主机访问权限。服务重启后请新建会话。",
            )
        } else if rpi(self.snapshot()) {
            tr(
                "RPi did not receive your text. Check the host model and session history.",
                "上一条消息未发送给 RPi。请检查主机上的模型与会话历史。",
            )
        } else {
            tr(
                "Codex did not receive this turn. Check stored files in Tab /manage.",
                "Codex 未收到本轮。Tab /manage 核对已存附件。",
            )
        }
        .into();
    }

    pub(in crate::tui::live) fn check_submission(&mut self) {
        let Some(drafts) = &mut self.position.drafts else {
            return;
        };
        let state = self.replay.snapshot();
        if !enabled(state)
            || state.epoch.as_str() != drafts.epoch
            || state.binding.binding_id.as_str() != drafts.binding
        {
            self.position.drafts = None;
            return;
        }
        let Some(submitted) = drafts.submitted.take() else {
            return;
        };
        if self.activity.history.refused(&submitted) {
            self.restore_unsent(submitted);
        } else if self.activity.history.needs_refresh(state.through_seq)
            || state.active_turn.as_ref().is_some_and(|active| {
                active.turn_id.as_str() == submitted.turn
                    && matches!(active.state.as_str(), "accepted" | "cancelling")
            })
        {
            drafts.submitted = Some(submitted);
        }
    }

    pub(super) async fn check_unknown(&mut self, wire: &Wire, token: &str) -> Result<(), Error> {
        let pending = self.position.uncertain.as_ref().ok_or(Error::Conflict)?;
        let lookup = Lookup {
            session_id: self.id().to_owned(),
            request_id: pending.request.clone(),
        };
        self.reconcile_receipt(wire.receipt(token, &lookup).await)?;
        self.refresh(wire, token, true).await?;
        Ok(())
    }

    // Only consume the visible draft if no edit has occurred since submission.
    fn take_uncertain(&mut self) -> Option<Box<crate::connections::UncertainTurn>> {
        let pending = self.position.uncertain.take()?;
        if let Some((text, context)) = &pending.message
            && *text == self.draft
            && *context == self.position.context
        {
            self.take_message();
            self.position.delivery = None;
        }
        self.recovery_notice = None;
        Some(pending)
    }

    pub(super) fn reconcile_receipt(
        &mut self,
        result: Result<Readback, Error>,
    ) -> Result<(), Error> {
        let pending = self.position.uncertain.as_ref().ok_or(Error::Conflict)?;
        let outcome = match result.and_then(|receipt| pending.observed(receipt)) {
            Ok(outcome) => outcome,
            Err(Error::Denied) => return Err(Error::Denied),
            Err(Error::Status(404 | 410)) => None,
            _ => {
                self.notice = tr(
                    "Receipt still unknown. Check history. Nothing resent.",
                    "回执仍未知，请核对历史。没有重发。",
                )
                .into();
                return Ok(());
            }
        };
        let Some(outcome) = outcome else {
            self.notice.clear();
            self.coding.focus = Focus::Composer(Panel::Unresolved {
                request: pending.request.clone(),
                message: pending.message.is_some(),
                uploads: pending
                    .message
                    .as_ref()
                    .is_some_and(|(_, ctx)| ctx.items.iter().any(Item::device)),
            });
            return Ok(());
        };
        let pending = self.take_uncertain().ok_or(Error::Conflict)?;
        self.notice = tr(
            "Original request found. Review its outcome in history. Nothing resent.",
            "已找到原请求。请核对历史中的结果。没有重发。",
        )
        .into();
        if pending.control.is_none()
            && let Some(message) = pending.message
        {
            self.record_submission(outcome, pending.request, message);
        }
        Ok(())
    }

    pub(super) fn stop_tracking(&mut self) {
        if let Some(pending) = self.take_uncertain()
            && let Some(message) = pending.message
        {
            self.drafts().saved.push_front(message);
        }
        self.notice = tr(
            "Outcome unknown. Nothing resent. Check history before sending again.",
            "结果未知。没有重发。再次发送前请核对历史。",
        )
        .into();
    }
}
