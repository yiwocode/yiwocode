//! The two mode tools run alone. No plan file, execution grant, implicit
//! approval or permission override is accepted on a mode transition.
use super::{Error, Result, Value};

pub(super) fn supported(name: &str) -> bool {
    matches!(name, "EnterPlanMode" | "ExitPlanMode")
}

pub(super) fn preview(name: &str, input: &Value, active: bool) -> Option<String> {
    if !input.as_object()?.is_empty() {
        return None;
    }
    Some(
        match (name, active) {
            ("EnterPlanMode", false) => {
                "Enter plan mode for this turn. Only the two mode tools are available."
            }
            ("ExitPlanMode", true) => {
                "Return to default mode for this turn. No plan execution or additional tools."
            }
            _ => return None,
        }
        .into(),
    )
}

#[derive(Default)]
pub(super) struct State {
    active: bool,
    approved: bool,
    observed: bool,
}

impl State {
    pub(super) fn active(&self) -> bool {
        self.active
    }
    pub(super) fn approve(&mut self, name: &str) -> Result<()> {
        if supported(name) {
            if self.approved || self.active == (name == "EnterPlanMode") {
                return Err(Error::Identity);
            }
            self.approved = true;
        }
        Ok(())
    }
    pub(super) fn observe(&mut self, frame: &Value, session: &str) -> Result<bool> {
        if frame["type"] != "system"
            || frame["subtype"] != "status"
            || frame["permissionMode"].is_null()
        {
            return Ok(false);
        }
        if !self.approved
            || self.observed
            || !frame["parent_tool_use_id"].is_null()
            || frame["session_id"] != session
            || !frame["status"].is_null()
            || !frame["uuid"].as_str().is_some_and(super::super::uuid)
            || frame["permissionMode"] != if self.active { "default" } else { "plan" }
        {
            return Err(Error::Identity);
        }
        self.observed = true;
        Ok(true)
    }
    pub(super) fn finish(&mut self, name: &str, success: bool) -> Result<Option<&'static str>> {
        if !supported(name) {
            return Ok(None);
        }
        if success != self.observed
            || success && (!self.approved || self.active == (name == "EnterPlanMode"))
        {
            return Err(Error::Identity);
        }
        self.approved = false;
        self.observed = false;
        if !success {
            return Ok(None);
        }
        self.active = !self.active;
        Ok(Some(if self.active {
            "Plan mode active · This turn only"
        } else {
            "Default mode restored · No execution granted"
        }))
    }
}

#[test]
fn claude_plan_transition_requires_approval_matching_status_and_result() {
    use super::json;
    let mut state = State::default();
    let frame = json!({"type":"system","subtype":"status","uuid":"12345678-1234-1234-1234-123456789abc","session_id":"a","permissionMode":"plan","status":null});
    assert!(preview("ExitPlanMode", &json!({}), false).is_none());
    assert!(preview("ExitPlanMode", &json!({"allowedPrompts":[]}), true).is_none());
    assert!(state.observe(&frame, "a").is_err());
    state.approve("EnterPlanMode").unwrap();
    assert!(state.finish("EnterPlanMode", true).is_err());
    assert!(state.observe(&frame, "b").is_err());
    assert!(state.observe(&frame, "a").unwrap());
    assert!(state.observe(&frame, "a").is_err());
    assert!(state.finish("EnterPlanMode", false).is_err());
    state.finish("EnterPlanMode", true).unwrap();
    assert!(state.active());
    state.approve("ExitPlanMode").unwrap();
    assert!(state.observe(&frame, "a").is_err());
    state.finish("ExitPlanMode", false).unwrap();
    assert!(state.active());
}
