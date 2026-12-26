//! Never resend a write when delivery is uncertain. Git has a scoped
//! readback by request ID. Worktree management requires manual inspection.
use super::{Consent, Draft, Error, Git, Plan, hash, id, provided};
use data_encoding::HEXLOWER;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use yiwocode_protocol::{VERSION, http};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    request_id: String,
    state: String,
    revision: u64,
    #[serde(
        default,
        deserialize_with = "provided",
        skip_serializing_if = "Option::is_none"
    )]
    commit_id: Option<String>,
}
fn decode(bytes: &[u8], key: &str, plan: Option<&Plan>) -> Result<(Value, u8), Error> {
    let row: Receipt = http::decode(VERSION, bytes)?;
    let code = match row.state.as_str() {
        "completed" => 0,
        "failed" => 1,
        "unknown" => 6,
        _ => return Err(Error::Protocol),
    };
    if row.request_id != key
        || row.revision > 9_007_199_254_740_991
        || row
            .commit_id
            .as_ref()
            .is_some_and(|s| code != 0 || !hash(s, 40))
        || plan.is_some_and(|p| {
            p.revision() != Some(row.revision)
                || (code == 0 && matches!(p, Plan::Commit { .. })) != row.commit_id.is_some()
        })
    {
        return Err(Error::Protocol);
    }
    Ok((serde_json::to_value(row)?, code))
}
fn managed(bytes: &[u8], default: &str, key: &str, plan: &Plan) -> Result<(Value, u8), Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ResultId {
        workspace_id: String,
    }
    let reply: ResultId = http::decode(VERSION, bytes)?;
    let workspace = reply.workspace_id;
    if !id(&workspace)
        || workspace == default
        || matches!(plan,Plan::WorktreeRemove{workspace_id,..} | Plan::WorktreeRename{workspace_id,..} if workspace_id!=&workspace)
    {
        return Err(Error::Protocol);
    }
    Ok((
        json!({"requestId":key,"state":"completed","workspaceId":workspace}),
        0,
    ))
}
impl Git<'_> {
    pub(super) fn digest(
        &self,
        draft: &Draft,
        preview: &str,
        overlap: bool,
    ) -> Result<String, Error> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.token.as_bytes()).map_err(|_| Error::Denied)?;
        mac.update(&serde_json::to_vec(&(
            "yiwo-git-v1",
            &self.wire.server,
            &self.wire.user,
            &self.wire.address,
            &self.target,
            &draft.request_id,
            &draft.plan,
            preview,
            overlap,
        ))?);
        Ok(HEXLOWER.encode(&mac.finalize().into_bytes()))
    }
    pub(crate) async fn receipt(
        &self,
        key: &str,
        plan: Option<&Plan>,
    ) -> Result<(Value, u8), Error> {
        self.access().await?;
        let raw = self
            .wire
            .request(
                &self.route(&format!("actions/{key}")),
                None,
                Some(self.token),
                200,
            )
            .await?;
        decode(&raw, key, plan)
    }
    pub async fn confirm(&self, consent: Consent) -> Result<(Value, u8), Error> {
        let Consent {
            draft,
            preview_id,
            digest,
        } = consent;
        if self.digest(&draft, &preview_id, self.access().await?)? != digest {
            return Err(Error::Conflict);
        }
        let Draft {
            request_id: key,
            plan,
        } = draft;
        let (path, body) = match &plan {
            Plan::WorktreeCreate {
                branch,
                expected_oid,
            } => (
                self.trees_route(),
                json!({"action":"create","branch":branch,"expectedOid":expected_oid,"confirm":true}),
            ),
            Plan::WorktreeRename {
                branch,
                new_branch,
                expected_oid,
                workspace_id,
            } => (
                self.trees_route(),
                json!({"action":"rename","branch":branch,"newBranch":new_branch,"expectedOid":expected_oid,"workspaceId":workspace_id,"confirm":true}),
            ),
            Plan::WorktreeRemove {
                branch,
                expected_oid,
                workspace_id,
            } => (
                self.trees_route(),
                json!({"action":"remove","branch":branch,"expectedOid":expected_oid,"workspaceId":workspace_id,"confirm":true}),
            ),
            _ => (
                self.route("actions"),
                json!({"previewId":preview_id,"plan":plan}),
            ),
        };
        let result = match self
            .wire
            .exchange(
                &path,
                Some(body.to_string()),
                Some(self.token),
                200,
                Some(&key),
            )
            .await
        {
            Ok(raw) if plan.revision().is_some() => decode(&raw, &key, Some(&plan)),
            Ok(raw) => managed(&raw, &self.target.workspace_id, &key, &plan),
            Err(e @ Error::Conflict) if plan.revision().is_none() => {
                return Err(Error::WorktreeConflict(Box::new(e)));
            }
            Err(Error::Status(410)) => return Err(Error::Conflict),
            // The server reauthorizes receipt access after publication.
            // A denial here cannot prove that the write was prevented.
            Err(e @ (Error::Denied | Error::RateLimited | Error::Status(404))) => {
                return Err(Error::GitAccessLost(Box::new(e)));
            }
            Err(e @ (Error::Conflict | Error::Status(400..=499))) => return Err(e),
            Err(e) => Err(e),
        };
        if let Ok(done @ (_, 0 | 1)) = result {
            return Ok(done);
        }
        if plan.revision().is_some() {
            match self.receipt(&key, Some(&plan)).await {
                Ok(out) => return Ok(out),
                Err(e @ (Error::Denied | Error::RateLimited | Error::Status(404))) => {
                    return Err(Error::GitAccessLost(Box::new(e)));
                }
                Err(_) => (),
            }
        }
        Ok((json!({"state":"unknown","requestId":key}), 6))
    }
}
