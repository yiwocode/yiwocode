//! Explicit Web changes to private session consent. The server derives the file from a live prompt.
use super::{Reply, Result, hex, random};
use crate::application::login::read_grants::{Access, Change, Scope};
use serde::Deserialize;
use serde_json::json;
use yiwocode_protocol::{command::Route, error::ErrorCode::InvalidArgument, http};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    binding_id: String,
    expected_revision: i64,
    version: i64,
    policy: i64,
    acl: i64,
    project: i64,
    mode: String,
    approval_id: Option<String>,
}

pub(super) fn change(session: &str, data: &[u8]) -> Result<Change> {
    let input: Request = http::decode(http::VERSION, data).map_err(|_| InvalidArgument)?;
    let scope = match (input.mode.as_str(), input.approval_id) {
        ("ask", None) => Scope::Ask,
        ("workspace", None) => Scope::Workspace,
        ("automatic", None) => Scope::Automatic,
        (mode @ ("file" | "action"), Some(id)) => {
            let key = hex(&random::<16>()?);
            let body = json!({"kind":"command","version":1,"type":"approval.respond","id":key,
                "sessionId":session,"expectedRevision":input.expected_revision,
                "payload":{"approvalId":id,"decision":"allow"}});
            let submission = crate::interfaces::commands::decode(
                Route::Http {
                    version: 1,
                    session_id: session,
                    idempotency_key: Some(&key),
                },
                body.to_string().as_bytes(),
            )?;
            if mode == "file" {
                Scope::File(submission)
            } else {
                Scope::Action(submission)
            }
        }
        _ => return Err(InvalidArgument),
    };
    Ok(Change {
        binding: input.binding_id,
        revision: input.expected_revision,
        version: input.version,
        policy: input.policy,
        acl: input.acl,
        project: input.project,
        scope,
    })
}

pub(super) fn response(id: &str, current: Access) -> Reply {
    Reply::new(json!({"sessionId":id,"bindingId":current.binding,"revision":current.revision,
        "version":current.version,"policy":current.policy,"acl":current.acl,"project":current.project,
        "actions":current.actions,"automatic":current.automatic,"action":current.action,"optional":current.optional,
        "enabled":current.enabled,"file":current.file,"workspace":current.workspace,"pending":current.pending}).to_string())
}

#[cfg(test)]
mod tests {
    use super::change;

    #[test]
    fn never_accept_a_client_file_path_or_an_unrelated_decision() {
        let session = "00000000000000000000000000000001";
        let mut body = serde_json::json!({"bindingId":"bound","version":0,"acl":1,"policy":1,"expectedRevision":1,"project":1,"mode":"file"});
        assert!(change(session, body.to_string().as_bytes()).is_err());
        body["approvalId"] = "read".into();
        assert!(change(session, body.to_string().as_bytes()).is_ok());
        body["mode"] = "workspace".into();
        assert!(change(session, body.to_string().as_bytes()).is_err());
        body["mode"] = "file".into();
        body["path"] = "outside".into();
        assert!(change(session, body.to_string().as_bytes()).is_err());
    }
}
