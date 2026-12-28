//! Claim one bounded live input for a running, correlated turn.
//! It shares its parent's writer. It never has a platform queue position.
use super::*;
use crate::infrastructure::login::dispatch::follow_up::audit;
use sqlx::SqliteConnection;

pub(super) async fn claim(
    db: &mut SqliteConnection,
    actor: &PasswordSession,
    server: &str,
    input: &Submission,
    turn: &str,
    action: crate::application::login::follow_up::LiveAction,
    now: i64,
) -> ProjectResult<Receipt> {
    let id = input.session.encode();
    let (binding,generation,capable,used,profile):(String,i64,bool,bool,String)=sqlx::query_as(
        "SELECT c.binding_id,a.generation,
         EXISTS(SELECT 1 FROM events e WHERE e.session_id=c.session_id AND e.turn_id=c.turn_id AND e.command_id=c.command_id
             AND e.kind='turn.started' AND json_extract(e.payload,'$.correlated')=1 AND (?='turn.follow_up' OR json_extract(e.payload,'$.steer')=1)),
         (SELECT count(*) FROM commands f WHERE f.session_id=c.session_id AND f.turn_id=c.turn_id AND f.operation IN ('turn.follow_up','turn.steer')) >= CASE WHEN b.namespace IN ('pi-native','rpi-native') THEN 64 ELSE 1 END,b.profile_id
         FROM turns t JOIN commands c USING(command_id,turn_id,session_id)
         JOIN outbox o USING(command_id) JOIN dispatch_attempts a USING(command_id)
         JOIN dispatch_claims d USING(command_id,generation)
         JOIN active_bindings b ON b.session_id=c.session_id AND b.binding_id=c.binding_id
         JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
            AND n.holder=d.holder AND n.generation=a.generation
         WHERE t.session_id=? AND t.turn_id=? AND t.state='running' AND o.state='attempting'
         AND ((b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END)
          OR (b.namespace='codex-native' AND ?='turn.steer') OR (b.namespace='pi-native' AND b.profile_id='pi' AND b.since_revision=1) OR (b.namespace='rpi-native' AND b.profile_id='rpi')) AND c.user_id=? AND c.server_id=?")
        .bind(action.operation()).bind(&id).bind(turn).bind(action.operation()).bind(&actor.user).bind(server)
        .fetch_optional(&mut *db).await?.ok_or(Error::Conflict)?;
    if !capable {
        return Err(Error::Unsupported);
    }
    if used {
        return Err(Error::Conflict);
    }
    if matches!(
        profile.as_str(),
        "pi" | "rpi" | "codex" | "codex-1" | "codex-2"
    ) {
        super::queue::validate_text(input, &profile)?;
    }
    let revision:i64=sqlx::query_scalar("UPDATE sessions SET revision=revision+1 WHERE session_id=? AND revision=? AND revision<9007199254740991 RETURNING revision")
        .bind(&id).bind(input.expected_revision).fetch_optional(&mut *db).await?.ok_or(Error::Conflict)?;
    let digest = Sha256::digest(input.canonical.as_slice());
    let command:String=sqlx::query_scalar(
        "INSERT INTO commands(command_id,server_id,user_id,session_id,request_id,device_id,device_bound,client,login_id,
         binding_id,operation,digest,canonical,revision,turn_id,recorded_at)
         VALUES(lower(hex(randomblob(16))),?,?,?,?,?,0,?,?,?,?,?,?,?,?,?) RETURNING command_id")
        .bind(server).bind(&actor.user).bind(&id).bind(&input.request).bind(actor.binding.device.as_slice())
        .bind(client(actor.binding)).bind(&actor.login_id).bind(binding).bind(action.operation()).bind(digest.as_slice())
        .bind(input.canonical.as_slice()).bind(revision).bind(turn).bind(now).fetch_one(&mut *db).await?;
    sqlx::query("INSERT INTO outbox(command_id,state) VALUES(?,'claimed')")
        .bind(&command)
        .execute(&mut *db)
        .await?;
    sqlx::query("INSERT INTO dispatch_claims(command_id,generation,holder,claimed_at) VALUES(?,?,randomblob(16),?)")
        .bind(&command).bind(generation).bind(now).execute(&mut *db).await?;
    audit(db, &command, "claimed", now).await?;
    Ok(Receipt {
        request_id: input.request.clone(),
        operation: action.operation().into(),
        revision,
        turn_id: turn.into(),
        state: "claimed".into(),
        attempt: None,
    })
}
