//! One verified completion per native generation. Never reuse an older
//! digest after a lost, interrupted or otherwise uncertain submission.
use super::{Error, Live, ProjectResult, Store, Target, Task, native_error};
use crate::infrastructure::grok::live::{Live as Grok, Start};
use sqlx::SqliteConnection;

pub(super) async fn prepare(
    store: &mut Store,
    target: &Target,
    command: &str,
) -> ProjectResult<Task> {
    use crate::infrastructure::grok::live::Turn;
    use yiwocode_protocol::native::turn::Choice;
    let tools = tools_enabled(&mut store.0, command).await?;
    let output = target.output.clone();
    let cwd = target.directory.clone();
    let id = target.thread.clone();
    let model = target.model.clone();
    let effort = target.effort.clone();
    let valid = yiwocode_protocol::native::model_id(&model)
        && yiwocode_protocol::native::grok_effort(&effort);
    let previous=sqlx::query_as::<_,(i64,Option<String>,Option<String>)>(
        "SELECT n.generation,h.request_id,h.digest FROM native_leases n
         LEFT JOIN bindings b ON b.namespace=n.namespace AND b.native_id=n.native_id
         LEFT JOIN commands c ON c.binding_id=b.binding_id AND c.operation IN ('turn.start','queue.add','queue.update')
         LEFT JOIN dispatch_attempts a ON c.command_id=a.command_id AND a.generation=n.generation
         LEFT JOIN grok_history h ON h.command_id=a.command_id
         WHERE n.namespace='grok-native' AND n.native_id=? ORDER BY a.generation DESC LIMIT 1")
        .bind(&id).fetch_optional(&mut store.0).await?;
    // A recorded fork must never fall back to creating an empty history.
    use crate::infrastructure::login::coding::grok::Parent;
    let branch = target.grok_parent.clone();
    Ok(Box::pin(async move {
        let turn = match &output {
            None => Turn::Ordinary,
            Some(choice @ Choice::ToolSet(_)) if tools => {
                Turn::Selected(choice.grok_tool().ok_or(Error::Unsupported)?)
            }
            Some(Choice::AppendPreset(name)) if name == "outline" => Turn::Outline,
            Some(Choice::PermissionMode(mode)) if tools && mode == "plan" => Turn::Plan,
            Some(Choice::OutputFields(fields)) if fields.valid() => {
                Turn::Structured(fields.clone())
            }
            _ => return Err(Error::Unsupported),
        };
        if !valid {
            return Err(Error::Conflict);
        }
        let start = match previous {
            None => match branch {
                Parent::None => Start::New,
                Parent::Pinned { parent, digest } => Start::Branch { parent, digest },
                Parent::Stale => return Err(Error::Conflict),
            },
            Some((n, Some(request), Some(digest))) => Start::Resume {
                generation: n.checked_add(1).ok_or(Error::Conflict)?,
                request,
                digest,
            },
            _ => return Err(Error::Conflict),
        };
        let peer = Grok::open(&cwd, &id, start, tools, &model, &effort, turn)
            .await
            .map_err(native_error)?;
        Ok((Live::Grok(Box::new(peer)), None))
    }))
}

pub(super) async fn finish(
    db: &mut SqliteConnection,
    command: &str,
    peer: &Grok,
) -> ProjectResult<bool> {
    let Some((request, digest)) = &peer.completed else {
        return Ok(false);
    };
    let n = sqlx::query(
        "INSERT INTO grok_history(command_id,request_id,digest)
       SELECT ?,?,? WHERE NOT EXISTS(SELECT 1 FROM grok_history WHERE request_id=?)",
    )
    .bind(command)
    .bind(request)
    .bind(digest)
    .bind(request)
    .execute(&mut *db)
    .await?;
    if peer.compactable && n.rows_affected() == 1 {
        sqlx::query("INSERT INTO grok_compactable(command_id) VALUES(?)")
            .bind(command)
            .execute(db)
            .await?;
    }
    Ok(n.rows_affected() == 1)
}

// A missing snapshot is a text-only submission, including pre-upgrade work.
async fn tools_enabled(db: &mut SqliteConnection, command: &str) -> ProjectResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM grok_tool_scopes WHERE command_id=? AND scope='workspace-v1')",
    )
    .bind(command)
    .fetch_one(db)
    .await?)
}

#[tokio::test]
async fn grok_upgrade_keeps_unsent_text_only_work_on_its_original_scope() {
    use sqlx::{Connection, Executor};
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    db.execute("CREATE TABLE commands(command_id TEXT PRIMARY KEY,operation TEXT);
        INSERT INTO commands VALUES('immediate','turn.start'),('queued','queue.add'),('edited','queue.update');").await.unwrap();
    db.execute(include_str!("../../../database/059_grok_tools.sql"))
        .await
        .unwrap();
    for id in ["immediate", "queued", "edited"] {
        let new_id = format!("new-{id}");
        sqlx::query("INSERT INTO commands SELECT ?,operation FROM commands WHERE command_id=?")
            .bind(&new_id)
            .bind(id)
            .execute(&mut db)
            .await
            .unwrap();
        crate::infrastructure::login::parameters::grok_scope(&mut db, &new_id)
            .await
            .unwrap();
        assert_eq!(
            tools_enabled(&mut db, &new_id).await.unwrap(),
            cfg!(any(target_os = "linux", windows))
        );
        assert!(!tools_enabled(&mut db, id).await.unwrap(), "{id}");
    }
}
