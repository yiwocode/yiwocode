//! Shared terminal input checks. A review binds an explicit caller selection
//! to a current service projection. No agent command contains file bytes.
pub(crate) mod composer;
pub(crate) mod files;
pub(crate) mod handoff;
pub(crate) mod native;

use crate::{Error, sessions::id, wire::Wire};
use serde_json::Value;
use yiwocode_protocol::events::{Replay, snapshot::Snapshot};

pub(crate) struct Room<'a> {
    pub wire: &'a Wire,
    pub token: &'a str,
    pub state: &'a Snapshot,
}

pub(crate) fn same_binding(a: &Snapshot, b: &Snapshot) -> bool {
    a.binding.binding_id == b.binding.binding_id
        && a.binding.profile_id == b.binding.profile_id
        && a.binding.profile_revision == b.binding.profile_revision
}

impl Room<'_> {
    fn session(&self) -> Result<&str, Error> {
        let s = self.state;
        if s.shared
            || s.state.as_str() != "active"
            || s.server_id.as_str() != self.wire.server
            || !id(s.session_id.as_str())
            || !id(s.binding.binding_id.as_str())
        {
            return Err(Error::Conflict);
        }
        Ok(s.session_id.as_str())
    }

    // Execution can lapse and return without changing the session revision
    // or the reader list. A prior file selection then needs a new decision.
    pub(crate) async fn file_snapshot(&self) -> Result<Replay, Error> {
        let fresh = self.wire.snapshot(self.token, self.session()?).await?;
        if fresh.snapshot().draft_reset != self.state.draft_reset {
            return Err(Error::Denied);
        }
        Ok(fresh)
    }

    async fn call(
        &self,
        suffix: &str,
        body: Option<String>,
        upload: Option<&str>,
    ) -> Result<Value, Error> {
        let path = format!("sessions/{}/{suffix}", self.session()?);
        let raw = self
            .wire
            .exchange(
                &path,
                body,
                Some(self.token),
                if upload.is_some() { 201 } else { 200 },
                upload,
            )
            .await?;
        let data: Value = yiwocode_protocol::http::decode(yiwocode_protocol::VERSION, &raw)?;
        let s = self.state;
        if data["sessionId"] != s.session_id.as_str()
            || (upload.is_none()
                && (data["revision"] != s.revision
                    || data["bindingId"] != s.binding.binding_id.as_str()
                    || data["profileId"] != s.binding.profile_id.as_str()
                    || data["profileRevision"] != s.binding.profile_revision))
        {
            return Err(Error::Protocol);
        }
        Ok(data)
    }
}

pub(crate) fn visible(value: &str) -> bool {
    !value.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{206f}'))
}
