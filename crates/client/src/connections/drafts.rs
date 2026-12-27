//! Only native text can survive a clean disconnect. The room checks its
//! authorized snapshot before showing any recovered content.
use super::{Connections, Error, RoomScope, Session, SessionDrafts};
use crate::{vault::Vault, wire::Wire};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    scope: RoomScope,
    text: String,
    saved: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pi_delivery: Option<Box<super::PiDelivery>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_pi: Vec<super::PiDelivery>,
}

impl Session<'_> {
    pub(crate) async fn load_drafts(&mut self, wire: &Wire) -> Result<bool, Error> {
        let state = &mut self.0.state;
        if state.drafts_loaded || !state.managed {
            return Ok(false);
        }
        state.drafts_loaded = true;
        let token = state.token.as_deref().ok_or(Error::Denied)?;
        let Some(bytes) = Vault::open(wire).await?.take_drafts(token)? else {
            return Ok(false);
        };
        let restored: Vec<Draft> = serde_json::from_slice(&bytes)?;
        for draft in restored {
            let sid = &draft.scope.session;
            if draft.text.len() > 8192
                || draft.saved.iter().any(|text| text.len() > 8192)
                || state.positions.contains_key(sid)
            {
                continue;
            }
            state
                .views
                .entry((String::new(), sid.clone()))
                .or_default()
                .draft = draft.text;
            let position = state.positions.entry(sid.clone()).or_default();
            if !draft.saved.is_empty() {
                position.drafts = Some(Box::new(SessionDrafts {
                    binding: draft.scope.binding.clone(),
                    epoch: draft.scope.epoch.clone(),
                    submitted: None,
                    saved: draft
                        .saved
                        .into_iter()
                        .map(|s| (s, Default::default()))
                        .collect(),
                }));
            }
            position.pi_delivery = draft
                .pi_delivery
                .filter(|pending| pending.text.len() <= 4096);
            if let Some(active) = &position.pi_delivery
                && draft.earlier_pi.len() < 64
                && draft
                    .earlier_pi
                    .iter()
                    .all(|p| p.admitted && p.turn == active.turn && p.text.len() <= 4096)
            {
                position.earlier_pi = draft.earlier_pi;
            }
            position.scope = Some(draft.scope);
        }
        Ok(true)
    }
}

impl super::Position {
    // The unresolved message may be in the editor or in a swapped slot.
    // Only independent edits may outlive the receipt tracking state.
    pub(crate) fn recoverable_text(&self, current: &str) -> (String, Vec<String>) {
        let pending = self
            .uncertain
            .as_ref()
            .and_then(|u| u.message.as_ref())
            .map(|(s, _)| s.as_str());
        let keep = |s: &str| !s.is_empty() && Some(s) != pending;
        let text = if keep(current) {
            current.to_owned()
        } else {
            String::new()
        };
        let saved = self
            .drafts
            .iter()
            .flat_map(|set| &set.saved)
            .filter(|(s, _)| keep(s))
            .map(|(s, _)| s.clone())
            .collect();
        (text, saved)
    }
}

impl Connections {
    pub(crate) async fn save_drafts(&self) -> Result<(), Error> {
        let mut result = Ok(());
        for target in self.targets() {
            let state = &target.state;
            if !state.managed || !state.drafts_loaded {
                continue;
            }
            let mut drafts = Vec::new();
            for (sid, position) in &state.positions {
                let Some(scope) = &position.scope else {
                    continue;
                };
                if scope.model.is_none() || scope.host.is_none() || scope.root.is_none() {
                    continue;
                }
                let current = state
                    .views
                    .get(&(String::new(), sid.clone()))
                    .map(|v| v.draft.as_str())
                    .unwrap_or_default();
                let (mut text, mut saved) = position.recoverable_text(current);
                // A message prepared with files or a running-turn decision
                // requires an explicit restore and fresh selections.
                if !text.is_empty()
                    && (position.context.active()
                        || position.delivery.is_some()
                        || position.uncertain.is_some())
                {
                    saved.insert(0, std::mem::take(&mut text));
                }
                if !text.is_empty() || !saved.is_empty() || position.pi_delivery.is_some() {
                    drafts.push(Draft {
                        scope: scope.clone(),
                        pi_delivery: position.pi_delivery.clone(),
                        earlier_pi: position.earlier_pi.clone(),
                        text,
                        saved,
                    });
                }
            }
            if !drafts.is_empty() {
                let raw = Zeroizing::new(serde_json::to_vec(&drafts)?);
                let token = state.token.as_deref().ok_or(Error::Denied)?;
                let store = Vault::open(&Wire::new(target)).await;
                match store.and_then(|v| v.save_drafts(token, &raw)) {
                    Ok(()) | Err(Error::Denied) => (),
                    Err(error) => result = Err(Error::DraftStorage(Box::new(error))),
                }
            }
        }
        result
    }
}

#[test]
fn replacing_a_device_discards_its_views_but_rotation_keeps_them() -> Result<(), Error> {
    let mut target = super::Target::new("home", "http://127.0.0.1:8111", &"a".repeat(32), "admin")?;
    let mut session = Session(&mut target);
    let token = |device: &str, secret: &str| {
        Zeroizing::new(format!("{}.{}", device.repeat(32), secret.repeat(64)))
    };
    session.keep_managed(token("a", "b"));
    session.view("", "one").draft = "device local".into();
    session.keep_managed(token("a", "c"));
    assert!(session.has_draft("one"));
    session.keep_managed(token("d", "e"));
    assert!(!session.has_draft("one"));
    Ok(())
}
