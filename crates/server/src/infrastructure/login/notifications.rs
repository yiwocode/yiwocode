//! Select, page and acknowledge only within the current authorization snapshot.
use super::{Store, authorization::current_authority};
use crate::application::login::{
    AuthResult, Clock, Failure, PasswordSession,
    notifications::{Alert, NotificationStore, Operation, Outcome, Target},
};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteRow};

fn decode(row: SqliteRow) -> AuthResult<Alert> {
    let target = match row.try_get("session_id")? {
        Some(session_id) => Some(Target {
            session_id,
            seq: row.try_get("seq")?,
            revision: row.try_get("revision")?,
        }),
        None => None,
    };
    Ok(Alert {
        id: row.try_get("id")?,
        kind: row.try_get("kind")?,
        recorded_at: row.try_get("recorded_at")?,
        read: row.try_get("seen")?,
        target,
    })
}

async fn visible(db: &mut SqliteConnection, user: &str, id: &str) -> AuthResult<Option<i64>> {
    Ok(
        sqlx::query_scalar("SELECT position FROM visible_notifications WHERE user_id=? AND id=?")
            .bind(user)
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

async fn apply(db: &mut SqliteConnection, user: &str, op: Operation) -> AuthResult<Outcome> {
    match op {
        Operation::MarkRead(id) => {
            let Some(position) = visible(db, user, &id).await? else {
                return Ok(Outcome::Missing);
            };
            // Marking is monotone and has one receipt for every key on this target.
            sqlx::query("UPDATE notifications SET seen=1 WHERE position=? AND seen=0")
                .bind(position)
                .execute(db)
                .await?;
            Ok(Outcome::Read(id))
        }
        Operation::ReadThrough(id) => {
            let Some(boundary) = visible(db, user, &id).await? else {
                return Ok(Outcome::Missing);
            };
            // The anchor is the last displayed high-water mark, never the newest arrival.
            sqlx::query(
                "UPDATE notifications SET seen=1 WHERE user_id=? AND seen=0
                AND position IN (SELECT position FROM visible_notifications
                    WHERE user_id=? AND position<=? AND seen=0)",
            )
            .bind(user)
            .bind(user)
            .bind(boundary)
            .execute(db)
            .await?;
            Ok(Outcome::ReadThrough(id))
        }
        Operation::List { cursor, limit } => {
            if !(1..=100).contains(&limit) {
                return Err(Failure::InvalidState);
            }
            let before = match cursor {
                None => i64::MAX,
                Some(id) => match visible(db, user, &id).await? {
                    Some(pos) => pos,
                    None => return Ok(Outcome::Missing),
                },
            };
            let rows = sqlx::query("SELECT id,kind,recorded_at,seen,session_id,seq,revision
                FROM visible_notifications WHERE user_id=? AND position<? ORDER BY position DESC LIMIT ?")
                .bind(user).bind(before).bind(limit + 1).fetch_all(db).await?;
            let more = rows.len() > usize::from(limit);
            let items = rows
                .into_iter()
                .take(limit.into())
                .map(decode)
                .collect::<AuthResult<Vec<_>>>()?;
            let next = items.last().filter(|_| more).map(|alert| alert.id.clone());
            Ok(Outcome::Page { items, next })
        }
    }
}

impl NotificationStore for Store {
    async fn notifications(
        &mut self,
        actor: &PasswordSession,
        op: Operation,
        clock: &Clock,
    ) -> AuthResult<Outcome> {
        let exposure = self.exposure();
        let mut tx = match op {
            Operation::MarkRead(_) | Operation::ReadThrough(_) => {
                self.0.begin_with("BEGIN IMMEDIATE").await?
            }
            Operation::List { .. } => self.0.begin().await?,
        };
        current_authority(&mut tx, actor, clock()?, exposure).await?;
        let result = apply(&mut tx, &actor.user, op).await?;
        tx.commit()
            .await
            .map_err(|e| Failure::Commit(Box::new(e)))?;
        Ok(result)
    }
}
