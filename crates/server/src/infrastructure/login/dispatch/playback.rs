//! Commit each bounded observation before waking subscribers. Only bounded
//! in-memory observations may be consumed synchronously in this transaction.
use super::{
    Clock, DispatchClaim, Failure, Job, ProjectResult, SessionId, Store, authorized, commit, one,
};
use crate::application::{
    login::playback::{Output, PlaybackStore},
    stream::StreamEvent,
};
use crate::infrastructure::pi::live::LimitFailure;
use serde_json::{Value, json};
use sqlx::{Connection, Sqlite, Transaction};
use zeroize::Zeroizing;

impl PlaybackStore for Store {
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    type Probe = super::probe::Host;
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn connect_probe(&mut self) -> ProjectResult<Option<Self::Probe>> {
        super::probe::Host::connect(self).await
    }
    #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
    async fn poll_probe(&mut self, host: &mut Self::Probe, clock: &Clock) -> ProjectResult<bool> {
        host.tick(self, clock).await
    }
    async fn runtime_settings(&mut self) -> ProjectResult<crate::domain::settings::Settings> {
        Ok(super::super::settings::current(&mut self.0).await?)
    }

    async fn pending(
        &mut self,
        after: Option<SessionId>,
    ) -> ProjectResult<Option<(SessionId, String)>> {
        let next: Option<(String,String)> = sqlx::query_as(
            "SELECT d.session_id,c.binding_id FROM ready_dispatch d JOIN commands c USING(command_id,session_id)
          WHERE d.namespace='mock-local' AND (d.profile_id='mock' OR d.profile_id GLOB 'mock-*')
          ORDER BY d.session_id<=?, d.session_id LIMIT 1",
        )
        .bind(after.map(|id|id.encode()).unwrap_or_default())
        .fetch_optional(&mut self.0)
        .await?;
        Ok(next
            .map(|(s, binding)| {
                SessionId::decode(&s)
                    .map(|id| (id, binding))
                    .ok_or(Failure::InvalidState)
            })
            .transpose()?)
    }

    async fn advance(
        &mut self,
        claim: &DispatchClaim,
        stream: &mut dyn Output,
        clock: &Clock,
    ) -> ProjectResult<bool> {
        let exposure = self.exposure();
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let lease = &claim.writer;
        let job = Job {
            command: claim.command.clone(),
            session: lease.session,
            login: lease.login.clone(),
        };
        let session = job.session.encode();
        let (turn, state, namespace,native): (String, String,String,String) = sqlx::query_as(
            "SELECT t.turn_id,t.state,b.namespace,b.native_id FROM commands c JOIN turns t USING(command_id)
             JOIN outbox o USING(command_id) JOIN dispatch_attempts a USING(command_id)
             JOIN dispatch_claims d ON d.command_id=a.command_id AND d.generation=a.generation
             JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
             JOIN native_leases n ON n.namespace=b.namespace AND n.native_id=b.native_id
             AND n.binding_id=b.binding_id AND n.generation=a.generation AND n.holder=d.holder
             WHERE c.session_id=? AND c.command_id=? AND c.login_id=? AND t.session_id=c.session_id
             AND t.turn_id=c.turn_id AND n.generation=? AND n.holder=? AND ((b.namespace='mock-local' AND (b.profile_id='mock' OR b.profile_id GLOB 'mock-*')) OR (b.profile_id='rpi-probe' AND b.namespace='rpi-isolated'))
             AND o.state='attempting' AND t.state IN ('accepted','running','waiting_approval','waiting_input','cancelling')",
        )
        .bind(&session)
        .bind(&claim.command)
        .bind(&lease.login)
        .bind(lease.generation)
        .bind(lease.holder.as_slice())
        .fetch_one(&mut *tx)
        .await?;
        let now = clock()?;
        let waiting = matches!(state.as_str(), "waiting_approval" | "waiting_input");
        if waiting || state == "cancelling" {
            super::interactions::confirm(&mut tx, &claim.command).await?;
        }
        let cancelled = claim.disconnected
            || state == "cancelling"
            || authorized(&mut tx, &job, now, exposure, self.3).await? != Some(claim.launch);
        if let Some(queue) = stream.native_queue()
            && matches!(state.as_str(), "running" | "cancelling")
        {
            use super::follow_up::{self, Action};
            match follow_up::advance(
                &mut tx,
                &claim.command,
                Some(queue),
                cancelled,
                now,
                exposure,
            )
            .await?
            {
                Action::Send(action, input) => {
                    use crate::application::login::follow_up::LiveAction;
                    commit(tx).await?;
                    let sent = match action {
                        LiveAction::Steer => queue.steer(input),
                        LiveAction::FollowUp => queue.submit(input),
                    };
                    if !sent {
                        return Err(Failure::InvalidState.into());
                    }
                    return Ok(false);
                }
                Action::Received => {
                    commit(tx).await?;
                    return Ok(false);
                }
                Action::Continue => {}
            }
        }
        if cancelled {
            if waiting || state == "cancelling" {
                super::interactions::invalidate(&mut tx, &claim.command, now).await?;
            }
            stream.cancel();
        } else if waiting {
            use super::interactions::{self, Action};
            match interactions::prepare(&mut tx, &claim.command, now, exposure, Some(true)).await? {
                Action::Check | Action::Obsolete => return Err(Failure::InvalidState.into()),
                Action::Wait => {
                    commit(tx).await?;
                    return Ok(false);
                }
                Action::Cancel => {
                    interactions::invalidate(&mut tx, &claim.command, now).await?;
                    stream.cancel();
                }
                Action::Send(reply) => {
                    commit(tx).await?;
                    if !stream.reply(reply) {
                        return Err(Failure::InvalidState.into());
                    }
                    return Ok(false);
                }
                Action::Resume => {}
            }
        }
        let Some(event) = stream.next() else {
            if namespace != "rpi-isolated" {
                return Err(Failure::InvalidState.into());
            }
            tx.rollback().await?;
            return Ok(false);
        };
        if matches!(
            event,
            StreamEvent::TurnCompleted | StreamEvent::TurnInterrupted | StreamEvent::TurnFailed
        ) && let Some(queue) = stream.native_queue()
        {
            super::follow_up::finish(&mut tx, &claim.command, queue, now).await?;
        }
        let context = Context {
            permission_denied: false,
            pi_limit: None,
            native_usage: None,
            live_input: 0,
            mock: namespace == "mock-local",
            correlated: stream.native_queue().is_some(),
            steer: stream.native_queue().is_some_and(|q| q.supports_steer()),
            session: &session,
            turn: &turn,
            command: &claim.command,
            now,
        };
        let issue = stream.interactive() && !cancelled && matches!(event, StreamEvent::TurnStarted);
        let observations = if !cancelled && matches!(event, StreamEvent::ToolCompleted(0)) {
            stream.file_evidence()
        } else {
            Vec::new()
        };
        let done = context.project(&mut tx, event, observations).await?;
        if issue {
            super::interactions::issue(&mut tx, &claim.command, lease.generation, now).await?;
        }
        if done {
            one(sqlx::query(
                "UPDATE native_leases SET binding_id=NULL,holder=NULL
                WHERE namespace=? AND native_id=? AND generation=? AND holder=?",
            )
            .bind(namespace)
            .bind(native)
            .bind(lease.generation)
            .bind(lease.holder.as_slice())
            .execute(&mut *tx)
            .await?
            .rows_affected())?;
        }
        commit(tx).await?;
        Ok(done)
    }
}

pub(super) struct Context<'a> {
    pub(super) permission_denied: bool,
    pub(super) pi_limit: Option<LimitFailure>,
    pub(super) native_usage: Option<crate::infrastructure::coding::NativeTotals>,
    pub(super) live_input: u8,
    mock: bool,
    pub(super) correlated: bool,
    pub(super) steer: bool,
    session: &'a str,
    turn: &'a str,
    command: &'a str,
    now: i64,
}

impl<'a> Context<'a> {
    fn item(&self, role: &str) -> String {
        match self.live_input {
            0 => format!("{}-{role}", self.turn),
            1 => format!("{}-native-{role}", self.turn),
            n => format!("{}-native-{n}-{role}", self.turn),
        }
    }

    pub(super) fn coding(session: &'a str, turn: &'a str, command: &'a str, now: i64) -> Self {
        Self {
            permission_denied: false,
            pi_limit: None,
            native_usage: None,
            live_input: 0,
            mock: false,
            correlated: false,
            steer: false,
            session,
            turn,
            command,
            now,
        }
    }

    pub(super) async fn append(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        kind: &str,
        item: Option<&str>,
        mut payload: Value,
        terminal: bool,
    ) -> ProjectResult<i64> {
        let (seq,revision):(i64,i64)=sqlx::query_as("UPDATE sessions SET last_seq=last_seq+1,revision=revision+?
            WHERE session_id=? AND last_seq<9007199254740991 AND revision<9007199254740991 RETURNING last_seq,revision")
            .bind(i64::from(terminal)).bind(self.session).fetch_one(&mut **tx).await?;
        payload["revision"] = json!(revision);
        sqlx::query("INSERT INTO events(session_id,seq,command_id,turn_id,item_id,recorded_at,kind,revision,payload)
            VALUES(?,?,?,?,?,?,?,?,?)").bind(self.session).bind(seq).bind(self.command).bind(self.turn)
            .bind(item).bind(self.now).bind(kind).bind(revision).bind(payload.to_string()).execute(&mut **tx).await?;
        Ok(seq)
    }

    pub(super) async fn message(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        role: &str,
        text: Option<&str>,
    ) -> ProjectResult<()> {
        let id = self.item(role);
        let seq = self
            .append(
                tx,
                "message.started",
                Some(&id),
                json!({"role":role}),
                false,
            )
            .await?;
        sqlx::query(
            "INSERT INTO items(session_id,item_id,turn_id,command_id,position,role,body,complete)
            VALUES(?,?,?,?,?,?,?,?)",
        )
        .bind(self.session)
        .bind(&id)
        .bind(self.turn)
        .bind(self.command)
        .bind(seq)
        .bind(role)
        .bind(text.unwrap_or_default())
        .bind(text.is_some())
        .execute(&mut **tx)
        .await?;
        if let Some(text) = text {
            self.append(tx, "message.delta", Some(&id), json!({"text":text}), false)
                .await?;
            self.append(tx, "message.completed", Some(&id), json!({}), false)
                .await?;
        }
        Ok(())
    }

    async fn start(&self, tx: &mut Transaction<'_, Sqlite>) -> ProjectResult<()> {
        one(sqlx::query(
            "UPDATE turns SET state=CASE WHEN state='accepted' THEN 'running' ELSE state END WHERE command_id=? AND state IN ('accepted','cancelling')",
        )
        .bind(self.command)
        .execute(&mut **tx)
        .await?
        .rows_affected())?;
        let raw: Vec<u8> = sqlx::query_scalar("SELECT canonical FROM commands WHERE command_id=?")
            .bind(self.command)
            .fetch_one(&mut **tx)
            .await?;
        let raw = Zeroizing::new(raw);
        let text = if !self.mock && super::super::composer::extended(&raw)? {
            super::super::composer::description(&raw)?
        } else {
            command_text(&raw)?
        };
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM queue_entries WHERE command_id=?)",
        )
        .bind(self.command)
        .fetch_one(&mut **tx)
        .await?
        {
            super::super::commands::queue::event(
                tx,
                self.command,
                "queue.dispatched",
                self.now,
                false,
            )
            .await?;
        }
        self.append(
            tx,
            "turn.started",
            None,
            if self.correlated {
                json!({"correlated":true,"steer":self.steer})
            } else {
                json!({})
            },
            false,
        )
        .await?;
        self.message(tx, "user", Some(&text)).await
    }

    pub(super) async fn project(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        event: StreamEvent,
        observations: Vec<(String, crate::domain::changes::Evidence)>,
    ) -> ProjectResult<bool> {
        use StreamEvent::*;
        let message = self.item("assistant");
        let tool = format!("{}-tool", self.turn);
        let agent = format!("{}-agent", self.turn);
        let (kind, id, payload) = match event {
            TurnStarted => {
                self.start(tx).await?;
                return Ok(false);
            }
            MessageStarted => {
                self.message(tx, "assistant", None).await?;
                return Ok(false);
            }
            Text(text) => {
                one(sqlx::query(
                    "UPDATE items SET body=body||? WHERE command_id=? AND item_id=? AND complete=0",
                )
                .bind(&text)
                .bind(self.command)
                .bind(&message)
                .execute(&mut **tx)
                .await?
                .rows_affected())?;
                ("message.delta", Some(message), json!({"text":text}))
            }
            MessageCompleted => {
                one(sqlx::query(
                    "UPDATE items SET complete=1 WHERE command_id=? AND item_id=? AND complete=0",
                )
                .bind(self.command)
                .bind(&message)
                .execute(&mut **tx)
                .await?
                .rows_affected())?;
                ("message.completed", Some(message), json!({}))
            }
            ToolStarted(name) => ("tool.started", Some(tool), json!({"name":name})),
            ToolOutput(text) => ("tool.delta", Some(tool), json!({"text":text})),
            ToolCompleted(code) => {
                let mut payload = json!({"exitCode":code});
                if !observations.is_empty() {
                    let changes = crate::domain::changes::Change::collect(observations)
                        .ok_or(Failure::InvalidState)?;
                    let entries: Vec<_> = changes
                        .into_iter()
                        .map(|change| {
                            let evidence: Vec<_> = change
                                .evidence
                                .into_iter()
                                .map(|item| item.label())
                                .collect();
                            json!({"path":change.path,"evidence":evidence})
                        })
                        .collect();
                    payload["fileEvidence"] = Value::Array(entries);
                }
                ("tool.completed", Some(tool), payload)
            }
            ToolFailed => ("tool.failed", Some(tool), json!({})),
            ChildSpawned => ("agent.spawned", None, json!({"agentId":agent})),
            ChildCompleted => (
                "agent.completed",
                None,
                json!({"agentId":agent,"state":"completed"}),
            ),
            ChildInterrupted => (
                "agent.completed",
                None,
                json!({"agentId":agent,"state":"interrupted"}),
            ),
            TurnCompleted => return self.finish(tx, "completed", "completed").await,
            TurnInterrupted => return self.finish(tx, "interrupted", "cancelled").await,
            TurnFailed => return self.finish(tx, "failed", "failed").await,
        };
        self.append(tx, kind, id.as_deref(), payload, false).await?;
        Ok(false)
    }

    async fn finish(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        state: &str,
        stage: &str,
    ) -> ProjectResult<bool> {
        one(sqlx::query("UPDATE turns SET state=? WHERE command_id=?")
            .bind(state)
            .bind(self.command)
            .execute(&mut **tx)
            .await?
            .rows_affected())?;
        one(sqlx::query("UPDATE outbox SET state=? WHERE command_id=?")
            .bind(stage)
            .bind(self.command)
            .execute(&mut **tx)
            .await?
            .rows_affected())?;
        sqlx::query("UPDATE items SET complete=1 WHERE command_id=? AND complete=0")
            .bind(self.command)
            .execute(&mut **tx)
            .await?;
        let payload = if let Some(limit) = self.pi_limit
            && state == "failed"
        {
            match limit {
                LimitFailure::Rate => json!({"rateLimited":true}),
                LimitFailure::Context => json!({"contextOverflow":true}),
            }
        } else if self.permission_denied {
            let mut payload = json!({"permissionDenied":true});
            if state == "completed"
                && let Some(usage @ crate::infrastructure::coding::NativeTotals::Agy { .. }) =
                    &self.native_usage
            {
                payload["nativeUsage"] = json!(usage);
            }
            payload
        } else if self.mock && state == "completed" {
            super::super::replay::display::completion(tx, self.session, self.command).await?
        } else if state == "completed"
            && let Some(totals) = &self.native_usage
        {
            json!({"nativeUsage": totals})
        } else {
            json!({})
        };
        let seq = self
            .append(tx, &format!("turn.{state}"), None, payload, true)
            .await?;
        sqlx::query("INSERT INTO dispatch_audit(command_id,seq,state,recorded_at) VALUES(?,?,?,?)")
            .bind(self.command)
            .bind(seq)
            .bind(stage)
            .bind(self.now)
            .execute(&mut **tx)
            .await?;
        Ok(true)
    }
}

pub(in crate::infrastructure::login) fn command_text(
    raw: &[u8],
) -> ProjectResult<Zeroizing<String>> {
    let value: Value =
        serde_json::from_slice(raw).map_err(|error| Failure::Storage(Box::new(error)))?;
    if let Some(op) = yiwocode_protocol::native::local::Local::part(&value["payload"]["content"][0])
        && value["type"] == "turn.start"
        && value["payload"] == op.payload()
    {
        return Ok(Zeroizing::new(op.line()));
    }
    let mut text = Zeroizing::new(String::new());
    for part in value["payload"]["content"]
        .as_array()
        .ok_or(Failure::InvalidState)?
    {
        if part["type"] != "text" {
            return Err(Failure::InvalidState.into());
        }
        text.push_str(part["text"].as_str().ok_or(Failure::InvalidState)?);
    }
    if text.is_empty() {
        return Err(Failure::InvalidState.into());
    }
    Ok(text)
}

#[cfg(test)]
#[test]
fn malformed_command_preserves_the_private_decode_error() {
    use crate::application::login::projects::Error;
    let Err(error) = command_text(br#"{"private":"#) else {
        panic!("invalid stored command")
    };
    assert!(!format!("{error:?} {error}").contains("private"));
    let Error::Login(Failure::Storage(source)) = error else {
        panic!("missing decode cause")
    };
    assert!(source.is::<serde_json::Error>());
    assert!(matches!(
        command_text(b"{}"),
        Err(Error::Login(Failure::InvalidState))
    ));
}
