//! Resume only a known clean or confirmed interrupted AGY exit. The next
//! occupied index and the turn outcome share the writer transaction.
use super::{
    Error, Live, ProjectResult, Running, Sqlite, Store, Target, Task, Transaction, native_error,
};

pub(super) async fn prepare(
    store: &mut Store,
    target: &Target,
    session: super::SessionId,
) -> ProjectResult<Task> {
    let workspace = target.directory.clone();
    let (workspace_id,server): (String,String) =
        sqlx::query_as("SELECT workspace_id,server_id FROM sessions CROSS JOIN server_meta WHERE singleton=1 AND session_id=?")
            .bind(session.encode())
            .fetch_one(&mut store.0)
            .await?;
    let reader = super::locations::resolve(
        &mut store.0,
        store.2.as_ref().ok_or(Error::Missing)?,
        &workspace_id,
    )
    .await?;
    use crate::infrastructure::agy::live::Turn;
    let turn = match &target.output {
        Some(yiwocode_protocol::native::turn::Choice::OutputFields(fields)) if fields.valid() => {
            Turn::Structured(fields.clone())
        }
        Some(yiwocode_protocol::native::turn::Choice::PermissionMode(mode)) if mode == "plan" => {
            Turn::Plan
        }
        None => Turn::Ordinary,
        _ => return Err(Error::Unsupported),
    };
    let thread = target.thread.clone();
    let model = target.model.clone();
    let effort = target.effort.clone();
    let revision = target.profile_revision;
    let (generation,position,resumable)=sqlx::query_as::<_,(i64,i64,bool)>(
        "SELECT n.generation,n.position,n.holder IS NULL AND EXISTS(
         SELECT 1 FROM bindings b JOIN commands c USING(binding_id) JOIN dispatch_attempts a USING(command_id)
         JOIN turns t ON t.command_id=c.command_id
         WHERE b.namespace=n.namespace AND b.native_id=n.native_id AND a.generation=n.generation
         AND t.state IN ('completed','interrupted'))
         FROM native_leases n WHERE n.namespace='agy-native' AND n.native_id=?")
        .bind(&thread).fetch_optional(&mut store.0).await?.unwrap_or((0,0,true));
    Ok(Box::pin(async move {
        if !resumable {
            return Err(Error::Conflict);
        }
        let mut live = crate::infrastructure::agy::live::Live::open(
            &workspace,
            &server,
            &model,
            &effort,
            (&thread, generation, position),
            revision,
            turn,
        )
        .await
        .map_err(native_error)?;
        live.bind(reader);
        Ok((Live::Agy(Box::new(live)), None))
    }))
}

pub(super) async fn advance(
    tx: &mut Transaction<'_, Sqlite>,
    running: &Running,
    position: Option<i64>,
) -> ProjectResult<bool> {
    let Some(position) = position else {
        return Ok(false);
    };
    let changed=sqlx::query("UPDATE native_leases SET position=? WHERE position<? AND namespace='agy-native'
        AND native_id=? AND generation=? AND holder=? AND binding_id=(SELECT binding_id FROM commands WHERE command_id=?)")
        .bind(position).bind(position).bind(&running.target.thread).bind(running.lease.generation)
        .bind(running.lease.holder.as_slice()).bind(&running.job.command)
        .execute(&mut **tx).await?;
    Ok(changed.rows_affected() == 1)
}
