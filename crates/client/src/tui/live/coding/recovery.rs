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
            tr("Not sent. Check host. F4 to archive and verify ACP history.","未发送。请检查主机。按 F4 归档并核对 ACP 历史。")
        } else if super::grok(self.snapshot()) {
            tr("Not sent to Grok. Check login and history. If the source changed, fork again from the source.","未发送给 Grok。请检查登录和历史。原会话有变化时请从原会话重新建分支。")
        } else if super::agy(self.snapshot()) {
            tr(
                "Not sent to AGY. Check the original host account, model and conversation, then recheck /status.",
                "未发送给 AGY。请核对原主机账号、模型和会话，再用 /status 复查。",
            )
        } else if super::claude(self.snapshot()) {
            tr(
                "Claude Code did not receive your message. Check host access. After a restart, create a new session.",
                "Claude Code 未收到消息。请检查主机访问权限。服务重启后请新建会话。",
            )
        } else if super::pi(self.snapshot()) {
            tr(
                "Pi did not receive your text. Check the host model and history.",
                "Pi 未收到消息。请检查主机模型和历史。",
            )
        } else if rpi(self.snapshot()) {
            tr(
                "RPi did not receive your text. Check the host model and session history.",
                "上一条消息未发送给 RPi。请检查主机上的模型与会话历史。",
            )
        } else {
            tr(
                "Unsent. Check host launch settings. Tab /manage for files.",
                "未发送。检查主机上的 Codex 启动配置。Tab /manage 核对附件。",
            )
        }
        .into();
    }

    pub(in crate::tui::live) fn check_submission(&mut self) {
        let Some(drafts) = &mut self.position.drafts else {
            return;
        };
        let state = self.replay.snapshot();
        let same = state.epoch.as_str() == drafts.epoch
            && state.binding.binding_id.as_str() == drafts.binding;
        // The archive is read-only. Reconcile the receipt only after
        // returning to the same active, authorized editor.
        if same && super::archived_acp(state) {
            return;
        }
        if !enabled(state) || !same {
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

    pub(in crate::tui::live) async fn recheck(
        &mut self,
        wire: &Wire,
        token: &str,
    ) -> Result<(), Error> {
        // Confirm the scope before checking an outstanding receipt or
        // offering any local disposition of the original message.
        if !self.offline && self.position.uncertain.is_none() {
            self.notice = tr(
                "Session refreshed. No requests repeated.",
                "会话已刷新，未重发请求。",
            )
            .into();
        }
        self.refresh(wire, token, super::super::Refresh::Check)
            .await?;
        if self.offline {
            return Ok(());
        }
        let Some(pending) = self.position.uncertain.as_ref() else {
            self.review_missing_pi();
            return Ok(());
        };
        let lookup = Lookup {
            session_id: self.id().to_owned(),
            request_id: pending.request.clone(),
        };
        let receipt = wire.receipt(token, &lookup).await;
        if let Err(error) = &receipt
            && self.lose_connection(error)
        {
            return Ok(());
        }
        self.reconcile_receipt(receipt)?;
        self.check_submission();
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

    pub(super) fn review_missing_pi(&mut self) {
        if let Some(pending) = &self.position.pi_delivery
            && pending.missing
        {
            self.coding.focus = Focus::Composer(Panel::Unresolved {
                request: pending.request.clone(),
                message: true,
                uploads: false,
            });
        }
    }

    pub(super) fn stop_tracking(&mut self, request: &str) {
        if self
            .position
            .pi_delivery
            .as_ref()
            .is_some_and(|p| p.request == request && p.missing)
        {
            if let Some(pending) = self.position.pi_delivery.take() {
                self.position.pi_delivery = self.position.earlier_pi.pop().map(Box::new);
                self.drafts()
                    .saved
                    .push_front((pending.text, Default::default()));
                self.recovery_notice = None;
            }
        } else if self
            .position
            .uncertain
            .as_ref()
            .is_some_and(|p| p.request == request)
            && let Some(pending) = self.take_uncertain()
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

impl Room {
    pub(super) fn hold_pi(
        &mut self,
        action: &super::Command,
        request: &str,
        revision: u64,
        result: &Result<Outcome, Error>,
    ) -> bool {
        let super::Command::Apply(
            control @ (super::Control::Steer(_) | super::Control::FollowUp(_)),
            _,
        ) = action
        else {
            return false;
        };
        if !(super::pi(self.snapshot()) || rpi(self.snapshot()))
            || matches!(
                result,
                Err(Error::Denied
                    | Error::PreviewExpired(_)
                    | Error::Conflict
                    | Error::RateLimited
                    | Error::Status(400 | 404 | 413 | 422))
            )
        {
            return false;
        }
        let (text, _) = self.take_message();
        self.position.delivery = None;
        self.coding.focus = Focus::Draft;
        if let Some(previous) = self.position.pi_delivery.take() {
            self.position.earlier_pi.push(*previous);
        }
        self.position.pi_delivery = Some(Box::new(crate::connections::PiDelivery {
            admitted: result.is_ok(),
            request: request.to_owned(),
            turn: control.reference().to_owned(),
            revision: revision + 1,
            follow_up: matches!(control, super::Control::FollowUp(_)),
            text,
            checked: None,
            missing: false,
        }));
        self.notice = if result.is_ok() {
            tr(
                "Waiting for the agent to receive the input.",
                "等待智能体接收本次输入。",
            )
        } else {
            tr(
                "Input receipt unknown. Ctrl+R checks without resending.",
                "输入回执未知。Ctrl+R 核对，不重发。",
            )
        }
        .into();
        true
    }

    pub(in crate::tui::live) async fn check_pi_delivery(
        &mut self,
        wire: &Wire,
        token: &str,
        force: bool,
    ) -> Result<bool, Error> {
        let Some(pending) = &self.position.pi_delivery else {
            return Ok(false);
        };
        let state = self.snapshot();
        if !(super::pi(state) || rpi(state)) || self.read_only() {
            self.position.pi_delivery = None;
            self.position.earlier_pi.clear();
            return Ok(true);
        }
        let live = state.active_turn.as_ref().is_some_and(|turn| {
            turn.turn_id.as_str() == pending.turn && turn.state.as_str() != "unknown"
        });
        let checkpoint = (state.through_seq / 32, live);
        if !force && pending.checked == Some(checkpoint) {
            return Ok(false);
        }
        let lookup = Lookup {
            session_id: self.id().to_owned(),
            request_id: pending.request.clone(),
        };
        lookup.validate()?;
        let control = if pending.follow_up {
            super::Control::FollowUp(pending.turn.clone())
        } else {
            super::Control::Steer(pending.turn.clone())
        };
        let expected = Outcome {
            operation: control.operation().into(),
            turn: pending.turn.clone(),
            revision: pending.revision,
            state: "accepted",
            attempt: None,
        };
        let status = wire
            .verify_control(
                token,
                &lookup,
                &expected,
                state.binding.binding_id.as_str(),
                &control,
            )
            .await;
        // Do not query an unavailable receipt every render tick. A new
        // checkpoint, reconnect or explicit refresh can try again.
        if let Some(pending) = &mut self.position.pi_delivery {
            pending.checked = Some(checkpoint);
            pending.missing = matches!(status, Err(Error::Status(404 | 410)));
            if !pending.missing
                && matches!(&self.coding.focus,Focus::Composer(Panel::Unresolved{request,..}) if *request == pending.request)
            {
                self.coding.focus = Focus::Draft;
            }
        }
        match status {
            Ok(status) => Ok(self.settle_pi(&status)),
            Err(Error::Denied) => Err(Error::Denied),
            Err(_) => Ok(false),
        }
    }

    pub(super) fn settle_pi(&mut self, status: &str) -> bool {
        let Some(pending) = self.position.pi_delivery.take() else {
            return false;
        };
        match status {
            "cancelled" => {
                if self.draft.is_empty()
                    && !self.position.context.active()
                    && self.position.delivery.is_none()
                    && !matches!(self.coding.focus, Focus::Composer(_))
                {
                    self.position.delivery =
                        Some((pending.turn, crate::connections::Delivery::Changed));
                    self.draft = pending.text;
                    self.position.caret = None;
                } else {
                    self.drafts()
                        .saved
                        .push_front((pending.text, Default::default()));
                }
                self.notice = tr(
                    "The agent did not receive the input. Draft kept.",
                    "智能体未接收本次输入。已保留草稿。",
                )
                .into();
            }
            "dispatched" | "completed" | "failed" => {
                self.notice = tr(
                    "The agent received the input. Check the response.",
                    "智能体已接收输入，请核对结果。",
                )
                .into();
            }
            _ => {
                self.position.pi_delivery = Some(pending);
                return false;
            }
        }
        self.position.pi_delivery = self.position.earlier_pi.pop().map(Box::new);
        self.recovery_notice = None;
        true
    }
}
