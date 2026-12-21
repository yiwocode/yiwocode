//! Small objects are published by one SQLite commit. No durable
//! attachment ID, temporary file or readable prefix exists before it.
use super::{Access, Error, Failure, Output, ProjectResult, Row, SessionId, SqliteConnection};
use crate::domain::{attachments::Object, authorization::AttachmentId};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

impl Access<'_> {
    pub(super) async fn upload(
        &self,
        db: &mut SqliteConnection,
        server: &str,
        now: i64,
        session: SessionId,
        object: Object,
        key: String,
    ) -> ProjectResult<Output> {
        // The caller has checked current writer rights, including on replay.
        let sid = session.encode();
        let key = Sha256::digest(key.as_bytes());
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM attachment_tombstones
            WHERE session_id=? AND server_id=? AND user_id=? AND upload_key=?)",
        )
        .bind(&sid)
        .bind(server)
        .bind(&self.actor.user)
        .bind(key.as_slice())
        .fetch_one(&mut *db)
        .await?
        {
            return Err(Error::Key);
        }
        let saved = sqlx::query(
            "SELECT attachment_id,name,media_type,size,sha256,content FROM attachments
           WHERE session_id=? AND server_id=? AND user_id=? AND upload_key=?",
        )
        .bind(&sid)
        .bind(server)
        .bind(&self.actor.user)
        .bind(key.as_slice())
        .fetch_optional(&mut *db)
        .await?;
        let encoded: String = if let Some(row) = saved {
            if row.try_get::<&str, _>("name")? != object.name()
                || row.try_get::<&str, _>("media_type")? != object.media()
                || row.try_get::<i64, _>("size")? != object.content().len() as i64
                || row.try_get::<&[u8], _>("sha256")? != object.digest()
            {
                return Err(Error::Key);
            }
            if row.try_get::<&[u8], _>("content")? != object.content() {
                return Err(Failure::InvalidState.into());
            }
            row.try_get("attachment_id")?
        } else {
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM archived_sessions WHERE session_id=?)",
            )
            .bind(&sid)
            .fetch_one(&mut *db)
            .await?
            {
                return Err(Error::Conflict);
            }
            sqlx::query_scalar("INSERT INTO attachments(attachment_id,session_id,server_id,user_id,device_id,upload_key,recorded_at,name,media_type,size,sha256,content)
               VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,?,?,?,?,?) RETURNING attachment_id")
               .bind(&sid).bind(server).bind(&self.actor.user).bind(self.actor.binding.device.as_slice())
               .bind(key.as_slice()).bind(now).bind(object.name()).bind(object.media())
               .bind(object.content().len() as i64).bind(object.digest().as_slice()).bind(object.content())
               .fetch_one(db).await?
        };
        let id = AttachmentId::decode(&encoded).ok_or(Failure::InvalidState)?;
        Ok(Output::Attachment {
            session,
            id,
            object,
            offset: None,
        })
    }

    pub(super) async fn download(
        &self,
        db: &mut SqliteConnection,
        session: SessionId,
        id: AttachmentId,
        offset: usize,
    ) -> ProjectResult<Output> {
        // Re-evaluate project membership and any share on every page.
        self.read(db, Some(session), None, None, 1)
            .await?
            .pop()
            .ok_or(Error::Missing)?;
        let object = load(db, session, id).await?;
        object.page(offset).ok_or(Error::Invalid)?;
        Ok(Output::Attachment {
            session,
            id,
            object,
            offset: Some(offset),
        })
    }
}

pub(super) async fn load(
    db: &mut SqliteConnection,
    session: SessionId,
    id: AttachmentId,
) -> ProjectResult<Object> {
    let row = sqlx::query(
        "SELECT name,media_type,sha256,size,content FROM attachments
            WHERE session_id=? AND attachment_id=?",
    )
    .bind(session.encode())
    .bind(id.encode())
    .fetch_optional(db)
    .await?
    .ok_or(Error::Missing)?;
    let content = Zeroizing::new(row.try_get::<Vec<u8>, _>("content")?);
    if row.try_get::<i64, _>("size")? != content.len() as i64 {
        return Err(Failure::InvalidState.into());
    }
    let digest = row
        .try_get::<&[u8], _>("sha256")?
        .try_into()
        .map_err(|_| Failure::InvalidState)?;
    let object = Object::checked(
        row.try_get("name")?,
        row.try_get("media_type")?,
        content,
        digest,
    )
    .ok_or(Failure::InvalidState)?;
    Ok(object)
}
