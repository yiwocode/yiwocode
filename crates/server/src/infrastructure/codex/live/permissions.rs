//! Display only documented permission fields. A preview never authorizes
//! a sandbox change, an environment switch or a persistent rule.
use super::{CodexError, Result, Value};

pub(super) fn known_command(params: &Value) -> bool {
    params.as_object().is_some_and(|fields| {
        fields.keys().all(|key| {
            matches!(
                key.as_str(),
                "threadId"
                    | "turnId"
                    | "itemId"
                    | "startedAtMs"
                    | "environmentId"
                    | "approvalId"
                    | "kind"
                    | "command"
                    | "cwd"
                    | "reason"
                    | "commandActions"
                    | "availableDecisions"
                    | "networkApprovalContext"
                    | "additionalPermissions"
                    | "proposedExecpolicyAmendment"
                    | "proposedNetworkPolicyAmendments"
            )
        })
    })
}

fn quoted(v: &Value) -> Result<&Value> {
    if v.as_str().is_some_and(|s| !s.is_empty()) {
        Ok(v)
    } else {
        Err(CodexError::Protocol.into())
    }
}

fn path(v: &Value) -> Result<String> {
    Ok(match v["type"].as_str() {
        Some("path") => quoted(&v["path"])?.to_string(),
        Some("glob_pattern") => format!("glob {}", quoted(&v["pattern"])?),
        Some("special") => {
            let special = &v["value"];
            let mut label = format!("special {}", quoted(&special["kind"])?);
            for key in ["path", "subpath"] {
                if !special[key].is_null() {
                    label.push_str(&format!(" {key} {}", quoted(&special[key])?));
                }
            }
            label
        }
        _ => return Err(CodexError::Protocol.into()),
    })
}

pub(super) fn describe(detail: &mut String, profile: &Value) -> Result<()> {
    if !profile.is_object() {
        return Err(CodexError::Protocol.into());
    }
    if !profile["network"].is_null() {
        let enabled = &profile["network"]["enabled"];
        if !enabled.is_null() && !enabled.is_boolean() {
            return Err(CodexError::Protocol.into());
        }
        detail.push_str(&format!("\nnetwork enabled: {enabled}"));
    }
    let fs = &profile["fileSystem"];
    if !fs.is_null() {
        if !fs.is_object() {
            return Err(CodexError::Protocol.into());
        }
        for key in ["read", "write", "entries"] {
            if fs[key].is_null() {
                continue;
            }
            for value in fs[key].as_array().ok_or(CodexError::Protocol)? {
                if key == "entries" {
                    detail.push_str(&format!(
                        "\n{} {}",
                        quoted(&value["access"])?,
                        path(&value["path"])?
                    ));
                } else {
                    detail.push_str(&format!("\n{key} {}", quoted(value)?));
                }
            }
        }
        if !fs["globScanMaxDepth"].is_null() {
            let depth = fs["globScanMaxDepth"]
                .as_u64()
                .ok_or(CodexError::Protocol)?;
            detail.push_str(&format!("\nGlob scan depth: {depth}"));
        }
    }
    Ok(())
}

pub(super) fn context(detail: &mut String, params: &Value) -> Result<()> {
    if !params["environmentId"].is_null() && params["environmentId"] != "local" {
        detail.push_str(&format!(
            "\nEnvironment: {}",
            quoted(&params["environmentId"])?
        ));
    }
    if !params["approvalId"].is_null() {
        detail.push_str("\nSeparate approval attempt. No previous grant applies.");
    }
    if !params["networkApprovalContext"].is_null() {
        let network = &params["networkApprovalContext"];
        detail.push_str(&format!("\nNetwork host: {}", quoted(&network["host"])?));
        if !network["protocol"].is_null() {
            detail.push_str(&format!(" via {}", quoted(&network["protocol"])?));
        }
    }
    if !params["additionalPermissions"].is_null() {
        describe(detail, &params["additionalPermissions"])?;
    }
    if !params["grantRoot"].is_null() {
        detail.push_str(&format!(
            "\nRequested write root: {}",
            quoted(&params["grantRoot"])?
        ));
    }
    Ok(())
}
