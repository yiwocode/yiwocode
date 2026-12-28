//! Compare the normalized operation before checking the revision for a new
//! request. The database writer lock covers authorization and receipt creation.

pub(super) mod decisions;
mod follow_up;
mod interrupt;
pub(super) mod queue;
mod resolve;

use super::{Store, parameters, projections, step_up::client, writers};
use crate::application::login::{
    Clock, PasswordSession,
    commands::{CommandStore, Intent, Queue, Receipt, Submission},
    projects::{Error, ProjectResult},
};
use crate::domain::authorization::SessionId;
use sha2::{Digest, Sha256};
use sqlx::{Connection, Row};

// Reject unsupported wire input before any attempt or queue mutation.
fn admissible(profile: &str, text: &str) -> bool {
    ordinary(super::coding::namespace(profile).unwrap_or_default(), text).is_some()
}

/// Admit the original draft and decode a literal exactly once at the receiver.
/// Never infer control intent from text, including previously persisted input.
pub(super) fn ordinary<'a>(namespace: &str, text: &'a str) -> Option<std::borrow::Cow<'a, str>> {
    use yiwocode_protocol::native::slash::{Route, resolve};
    if !super::super::coding::valid_prompt(text)
        || text.contains('\0')
        || (matches!(namespace, "acp-native" | "grok-native")
            && text
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .starts_with('!'))
    {
        return None;
    }
    match resolve(text, &[], None) {
        Route::Text(raw) => Some(raw.into()),
        Route::Literal(literal)
            if matches!(namespace, "codex-native" | "pi-native" | "claude-native") =>
        {
            Some(literal.into())
        }
        _ => None,
    }
}

fn require_checked(input: &Submission, binding: &str) -> ProjectResult<()> {
    match input.checked_binding.as_deref() {
        None => Err(Error::Expired),
        Some(bound) if bound == binding => Ok(()),
        Some(_) => Err(Error::Conflict),
    }
}

impl CommandStore for Store {
    type Verification = super::composer::Prepared;

    async fn validation(
        &mut self,
        actor: &PasswordSession,
        command: &Submission,
        clock: &Clock,
    ) -> ProjectResult<Self::Verification> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        writers::authorize(&mut tx, actor, command.session, clock, exposure, self.3).await?;
        let result = super::composer::prepare(
            &mut tx,
            command.session,
            self.2.as_ref(),
            &command.canonical,
        )
        .await?;
        tx.commit().await.map_err(super::commit_failure)?;
        Ok(result)
    }

    async fn verify(
        input: Self::Verification,
    ) -> ProjectResult<crate::application::login::composer::Scope> {
        let scope = input.plan.scope.clone();
        input.materialize().await?;
        Ok(scope)
    }
    async fn context_plan(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        clock: &Clock,
    ) -> ProjectResult<crate::application::login::composer::Plan> {
        let exposure = self.exposure();
        let mut tx = self.0.begin().await?;
        writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
        let plan = super::composer::plan(&mut tx, session, self.2.as_ref()).await?;
        tx.commit().await.map_err(super::commit_failure)?;
        Ok(plan)
    }
    async fn receipt(
        &mut self,
        actor: &PasswordSession,
        session: SessionId,
        request: &str,
        submission: Option<&Submission>,
        limits: crate::MockLimits,
        clock: &Clock,
    ) -> ProjectResult<Receipt> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let replying = matches!(submission.map(|s| &s.intent), Some(Intent::Respond { .. }));
        if replying
            || (submission.is_none() && decisions::exists(&mut tx, actor, session, request).await?)
        {
            let now = clock()?;
            let (server, _) =
                super::authorization::current_authority(&mut tx, actor, now, exposure).await?;
            let result =
                decisions::respond(&mut tx, actor, &server, session, request, submission, now)
                    .await?;
            tx.commit().await.map_err(super::commit_failure)?;
            return Ok(result);
        }
        let server = writers::authorize(&mut tx, actor, session, clock, exposure, self.3).await?;
        let id = session.encode();
        let prior = sqlx::query(
            "SELECT c.operation AS receipt_operation,c.device_bound,c.device_id,c.login_id,c.digest,c.revision,c.turn_id,
             c.binding_id,a.attempt_id,original.operation,coalesce(ha.attempt_id,hc2.attempt_id) AS handoff_id,
             CASE WHEN closed.command_id IS NOT NULL THEN 'closed' ELSE o.state END AS dispatch_state,
             CASE WHEN hc.command_id IS NOT NULL OR hc2.command_id IS NOT NULL THEN 'closed'
                  WHEN ha.command_id IS NOT NULL THEN coalesce(ho.state,'unknown')
                  WHEN closed.command_id IS NOT NULL THEN 'closed'
                  WHEN c.operation='queue.cancel' THEN 'cancelled' WHEN c.operation='turn.interrupt' THEN target.state WHEN g.command_id IS NULL THEN 'blocked' ELSE o.state END AS state
             FROM commands c LEFT JOIN outbox o USING(command_id)
             LEFT JOIN dispatch_grants g USING(command_id)
             LEFT JOIN handoff_attempts ha ON ha.command_id=c.command_id
             LEFT JOIN handoff_outcomes ho ON ho.attempt_id=ha.attempt_id
             LEFT JOIN handoff_closures hc ON hc.attempt_id=ha.attempt_id
             LEFT JOIN handoff_closures hc2 ON hc2.command_id=c.command_id
             LEFT JOIN turns target ON target.turn_id=c.turn_id AND target.session_id=c.session_id
             LEFT JOIN dispatch_resolutions r ON r.command_id=c.command_id
             LEFT JOIN dispatch_attempts a ON a.command_id=c.command_id OR a.attempt_id=r.attempt_id
             LEFT JOIN dispatch_resolutions closed ON closed.attempt_id=a.attempt_id
             LEFT JOIN commands original ON original.command_id=a.command_id AND original.session_id=c.session_id
             WHERE c.server_id=? AND c.user_id=? AND c.session_id=? AND c.request_id=?",
        )
        .bind(&server)
        .bind(&actor.user)
        .bind(&id)
        .bind(request)
        .fetch_optional(&mut *tx)
        .await?;
        let receipt = if let Some(row) = prior {
            let operation: &str = row.try_get("receipt_operation")?;
            if matches!(operation, "approval.respond" | "input.respond") {
                // A different operation still requires access to the saved
                // response before reporting an idempotency conflict.
                decisions::respond(&mut tx, actor, &server, session, request, None, clock()?)
                    .await?;
                return Err(Error::Key);
            }
            if !matches!(
                operation,
                "turn.start"
                    | "handoff.confirm"
                    | "dispatch.resolve"
                    | "turn.interrupt"
                    | "turn.steer"
                    | "turn.follow_up"
                    | "queue.add"
                    | "queue.update"
                    | "queue.cancel"
            ) || (row.try_get::<bool, _>("device_bound")?
                && (row.try_get::<&[u8], _>("device_id")? != actor.binding.device.as_slice()
                    || row.try_get::<&[u8], _>("login_id")? != actor.login_id.as_slice()))
            {
                return Err(Error::Missing);
            }
            if let Some(input) = submission
                && Sha256::digest(input.canonical.as_slice()).as_slice()
                    != row.try_get::<&[u8], _>("digest")?
            {
                return Err(Error::Key);
            }
            Receipt {
                request_id: request.into(),
                operation: operation.into(),
                revision: row.try_get("revision")?,
                turn_id: row.try_get("turn_id")?,
                attempt: if let Some(id) = row.try_get::<Option<String>, _>("handoff_id")? {
                    Some(crate::application::login::dispatch::Attempt {
                        id,
                        binding: row.try_get("binding_id")?,
                        operation: "handoff.confirm".into(),
                        state: row.try_get("state")?,
                        turn: row.try_get("turn_id")?,
                    })
                } else {
                    super::dispatch::projection(&row)?
                },
                state: row.try_get("state")?,
            }
        } else {
            let input = submission.ok_or(Error::Missing)?;
            // A new confirmation must go through private preview verification.
            if matches!(input.intent, Intent::Confirm { .. }) {
                return Err(Error::Expired);
            }
            if matches!(input.intent, Intent::CloseWithoutRetry { .. })
                && self
                    .4
                    .transfers
                    .iter()
                    .any(|(id, slot)| *id == session && slot.strong_count() != 0)
            {
                return Err(Error::Busy);
            }
            if let Intent::CloseWithoutRetry { attempt } = &input.intent
                && let Some(receipt) =
                    super::delivery::close(&mut tx, actor, input, attempt, clock()?).await?
            {
                tx.commit().await.map_err(super::commit_failure)?;
                return Ok(receipt);
            }
            super::holds::require_free(&mut tx, &id).await?;
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=?)",
            )
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?
            {
                return Err(Error::Conflict);
            }
            if let Intent::Live { turn, action } = &input.intent {
                let receipt =
                    follow_up::claim(&mut tx, actor, &server, input, turn, *action, clock()?)
                        .await?;
                tx.commit().await.map_err(super::commit_failure)?;
                return Ok(receipt);
            }
            if matches!(
                input.intent,
                Intent::Queue(Queue::Add { .. })
                    | Intent::TextStart(_)
                    | Intent::Subagent
                    | Intent::NativeChoice(_)
                    | Intent::Composed(_)
                    | Intent::NativeEffort
            ) {
                super::locations::verify_session(&mut tx, self.2.as_ref(), &id).await?;
            }
            if matches!(input.intent, Intent::Queue(_)) {
                let receipt = queue::change(
                    &mut tx,
                    actor,
                    &server,
                    input,
                    clock()?,
                    exposure,
                    self.2.as_ref(),
                )
                .await?;
                tx.commit().await.map_err(super::commit_failure)?;
                return Ok(receipt);
            }
            if matches!(input.intent, Intent::CloseWithoutRetry { .. })
                && self
                    .4
                    .transfers
                    .iter()
                    .any(|(id, slot)| *id == session && slot.strong_count() != 0)
            {
                return Err(Error::Busy);
            }
            if let Intent::CloseWithoutRetry { attempt } = &input.intent {
                let receipt =
                    resolve::close(&mut tx, actor, &server, input, attempt, clock()?).await?;
                tx.commit().await.map_err(super::commit_failure)?;
                return Ok(receipt);
            }
            if let Intent::Interrupt { turn } = &input.intent {
                let receipt =
                    interrupt::request(&mut tx, actor, &server, input, turn, clock()?).await?;
                tx.commit().await.map_err(super::commit_failure)?;
                return Ok(receipt);
            }
            let overrides = match input.intent {
                Intent::TextStart(o) => o,
                Intent::Composed(_)
                | Intent::NativeEffort
                | Intent::Subagent
                | Intent::NativeChoice(_) => None,
                _ => return Err(Error::Unsupported),
            };
            let expected = input.expected_revision;
            let revision = expected
                .checked_add(1)
                .filter(|r| *r <= 9007199254740991)
                .ok_or(Error::Conflict)?;
            let body = &input.canonical;
            let digest = Sha256::digest(body.as_slice());
            let (binding, profile): (String, String) = sqlx::query_as(
                "SELECT binding_id,profile_id FROM active_bindings
                WHERE session_id=? AND (namespace IN ('codex-native','rpi-native','claude-native','pi-native','grok-native','agy-native','acp-native') OR profile_id IN ('mock','rpi-probe') OR (profile_id GLOB 'mock-*' AND namespace='mock-local'))",
            )
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::Unsupported)?;
            let coding = super::coding::namespace(&profile).is_some();
            let mut uploads = Vec::new();
            if let Intent::NativeChoice(choice) = &input.intent {
                use yiwocode_protocol::native::turn::Choice;
                let allowed = match (profile.as_str(), choice) {
                    ("pi", Choice::Local(op)) => op.pi_local(),
                    ("rpi", Choice::Local(op)) => op.rpi_local(),
                    ("codex" | "codex-1" | "codex-2", Choice::Local(op)) => op.codex_local(),
                    ("claude", Choice::Local(op)) => op.claude_local(),
                    ("grok", choice) if choice.grok_tool().is_some() => true,
                    ("grok", Choice::AppendPreset(name)) => name == "outline",
                    ("agy" | "grok", Choice::PermissionMode(mode)) => mode == "plan",
                    ("agy" | "grok", Choice::OutputFields(fields)) => fields.valid(),
                    ("claude", choice) => choice.grok_tool().is_none(),
                    _ => false,
                };
                if !allowed {
                    return Err(Error::Unsupported);
                }
            }
            if matches!(input.intent, Intent::Subagent) {
                if !matches!(profile.as_str(), "pi" | "codex" | "codex-1" | "codex-2") {
                    return Err(Error::Unsupported);
                }
                let prompt = super::dispatch::command_text(body)?;
                if !yiwocode_protocol::native::slash::delegation(&prompt) {
                    return Err(Error::Invalid);
                }
            }
            if matches!(input.intent, Intent::NativeEffort) && !coding && profile != "rpi-probe" {
                return Err(Error::Invalid);
            }
            if matches!(input.intent, Intent::Composed(_) | Intent::NativeEffort)
                || (coding && overrides.is_some())
            {
                if !matches!(
                    super::coding::namespace(&profile),
                    Some(
                        "codex-native"
                            | "claude-native"
                            | "pi-native"
                            | "rpi-native"
                            | "grok-native"
                    )
                ) {
                    return Err(Error::Unsupported);
                }
                let Intent::Composed(Some(verified)) = &input.intent else {
                    return Err(Error::Expired);
                };
                let prepared =
                    super::composer::prepare(&mut tx, session, self.2.as_ref(), body).await?;
                if &prepared.plan.scope != verified.as_ref() {
                    return Err(Error::Conflict);
                }
                uploads = prepared.uploads;
            } else if coding
                && !matches!(
                    input.intent,
                    Intent::Subagent
                        | Intent::NativeChoice(yiwocode_protocol::native::turn::Choice::Local(_))
                )
            {
                let text = super::dispatch::command_text(body)?;
                if !admissible(&profile, &text) {
                    return Err(
                        if text.contains('\0') || !super::super::coding::valid_prompt(&text) {
                            Error::Invalid
                        } else {
                            Error::Unsupported
                        },
                    );
                }
            }
            if coding
                && matches!(
                    input.intent,
                    Intent::TextStart(None) | Intent::Subagent | Intent::NativeChoice(_)
                )
            {
                require_checked(input, &binding)?;
            }
            if profile == "rpi-probe" {
                if overrides.is_some() {
                    return Err(Error::Unsupported);
                }
                if sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM commands WHERE session_id=? AND operation='turn.start'",
                )
                .bind(&id)
                .fetch_one(&mut *tx)
                .await?
                    >= 2
                {
                    return Err(Error::Conflict);
                }
                #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
                super::dispatch::probe::validate(body)?;
                #[cfg(not(all(feature = "rpi-acceptance", target_os = "linux")))]
                return Err(Error::Unsupported);
            }
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1
                AND state NOT IN ('completed','interrupted','failed','closed'))
                OR EXISTS(SELECT 1 FROM queue_entries q JOIN outbox o USING(command_id)
                    WHERE q.session_id=?1 AND o.state IN ('queued','claimed'))",
            )
            .bind(&id)
            .fetch_one(&mut *tx)
            .await?;
            if active
                || (profile != "acp"
                    && profile != "rpi-probe"
                    && self.4.slots_full(&mut tx, limits, true, false).await?)
                || (profile != "rpi-probe" && super::dispatch::full(&mut tx, limits, true).await?)
            {
                return Err(Error::Busy);
            }
            let changed =
                sqlx::query("UPDATE sessions SET revision=? WHERE session_id=? AND revision=?")
                    .bind(revision)
                    .bind(&id)
                    .bind(expected)
                    .execute(&mut *tx)
                    .await?;
            if changed.rows_affected() != 1 {
                return Err(Error::Conflict);
            }
            let turn: String = sqlx::query_scalar("SELECT lower(hex(randomblob(16)))")
                .fetch_one(&mut *tx)
                .await?;
            let now = clock()?;
            let command:String=sqlx::query_scalar(
                "INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,
                device_id,device_bound,client,login_id,binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
                VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?,'turn.start',?,?,?,?,?) RETURNING command_id")
                .bind(server).bind(&actor.user).bind(&id).bind(request).bind(actor.binding.device.as_slice())
                .bind(input.device_bound).bind(client(actor.binding)).bind(&actor.login_id)
                .bind(binding).bind(digest.as_slice()).bind(body.as_slice()).bind(revision).bind(&turn).bind(now)
                .fetch_one(&mut *tx).await?;
            for (id, _) in uploads {
                sqlx::query("INSERT INTO attachment_links(attachment_id,command_id) VALUES(?,?)")
                    .bind(id.encode())
                    .bind(&command)
                    .execute(&mut *tx)
                    .await?;
            }
            if profile == "grok" {
                parameters::grok_scope(&mut tx, &command).await?;
            } else if !coding && profile != "rpi-probe" {
                let (launch, _) =
                    parameters::resolve(&mut tx, &id, overrides.unwrap_or_default()).await?;
                parameters::snapshot(&mut tx, &command, launch).await?;
            }
            projections::accept(&mut tx, session, &command, &turn, revision, now).await?;
            Receipt {
                request_id: request.into(),
                operation: "turn.start".into(),
                revision,
                turn_id: turn,
                attempt: None,
                state: "queued".into(),
            }
        };
        tx.commit().await.map_err(super::commit_failure)?;
        Ok(receipt)
    }
}

#[cfg(test)]
mod slash_tests {
    #[test]
    fn control_text_is_never_an_ordinary_native_message() {
        for profile in [
            "pi", "rpi", "codex", "codex-1", "codex-2", "agy", "claude", "acp", "grok",
        ] {
            for text in [
                "/compact",
                " /Compact",
                "/unknown 🐧",
                "/subagent run",
                "\u{feff} /model",
                "/",
                "/help\nmore",
            ] {
                assert!(!super::admissible(profile, text), "{profile}");
            }
            for text in ["try /model", "> /help", "\x60\x60\x60\n/task\n\x60\x60\x60"] {
                assert!(super::admissible(profile, text), "{profile}");
            }
        }
    }
}
