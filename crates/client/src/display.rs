//! A live projection belongs to one authorized snapshot, never to replay,
//! saved session state, commands or diagnostics. Invalid projections vanish.
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use yiwocode_protocol::events::snapshot::Snapshot;

const MAX: u64 = 9_007_199_254_740_991;
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

pub(crate) use yiwocode_protocol::display::Thinking;
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct View {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub thinking: Option<Thinking>,
    version: u64,
    kind: String,
    r#type: String,
    session_id: String,
    binding_id: String,
    through_seq: u64,
    pub serial: u64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub context_coverage: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Item {
    pub key: String,
    pub kind: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub text: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub scope: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub unit: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub window_ms: Option<u64>,
}

impl View {
    pub fn snapshot(bytes: &[u8], state: &Snapshot) -> Option<Self> {
        #[derive(Deserialize)]
        struct Envelope {
            display: Option<serde_json::Value>,
        }
        if state.state.as_str() != "active" {
            return None;
        }
        let Ok(Envelope { display: Some(raw) }) = serde_json::from_slice(bytes) else {
            return None;
        };
        // Replay has already checked the JSON budget and duplicate fields.
        // Serde also accepts positional structs. Only named maps are v1.
        let items = raw.as_object()?.get("items")?.as_array()?;
        if items.len() > 128 || !items.iter().all(serde_json::Value::is_object) {
            return None;
        }
        if raw.get("thinking").is_some_and(|value| !value.is_object()) {
            return None;
        }
        let Ok(view) = serde_json::from_value::<View>(raw) else {
            return None;
        };
        view.matches(
            state.session_id.as_str(),
            state.binding.binding_id.as_str(),
            state.through_seq,
        )
        .then_some(view)
    }

    fn matches(&self, session: &str, binding: &str, through: u64) -> bool {
        if self.version != 1
            || self.kind != "display"
            || self.r#type != "display.updated"
            || self.session_id != session
            || self.binding_id != binding
            || self.through_seq != through
            || !(1..=MAX).contains(&self.serial)
            || self
                .thinking
                .as_ref()
                .is_some_and(|t| !t.valid() || (!t.text.is_empty() && !eligible(&t.text)))
            || self.items.len() > 128
            || !matches!(
                self.context_coverage.as_deref(),
                None | Some("partial" | "complete")
            )
        {
            return false;
        }
        let mut ids = HashSet::new();
        let mut size = 0;
        let mut context = 0;
        let mut compressing = false;
        let mut used = None;
        let mut parts = 0;
        let mut sum = 0;
        for item in &self.items {
            let Some(bytes) = item.checked_size() else {
                return false;
            };
            size += bytes;
            if size > 65536 || !ids.insert(item.identity()) {
                return false;
            }
            let key = item.key.as_str();
            if key.starts_with("context.") {
                context += 1;
            }
            compressing |= key == "context.state";
            if self.context_coverage.as_deref() == Some("complete")
                && (key == "context.used" || key.starts_with("context.part."))
            {
                let Some(n) = item.value else { return false };
                if item.scope.as_deref() != Some("binding")
                    || item.unit.as_deref() != Some("tokens")
                    || n.fract() != 0.
                    || !(0.0..=MAX as f64).contains(&n)
                {
                    return false;
                }
                if key == "context.used" {
                    used = Some(n as u64)
                } else {
                    sum += n as u64;
                    parts += 1;
                }
            }
        }
        (!compressing || context == 1)
            && (self.context_coverage.as_deref() != Some("complete")
                || (parts > 0 && used == Some(sum)))
    }
}

impl Item {
    pub fn identity(&self) -> (&str, &str, Option<&str>) {
        (
            &self.key,
            self.scope.as_deref().unwrap_or("binding"),
            self.turn_id.as_deref(),
        )
    }
    fn checked_size(&self) -> Option<usize> {
        let key = &self.key;
        if key.len() > 128
            || !key.as_bytes().first()?.is_ascii_lowercase()
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
            || !eligible(key)
        {
            return None;
        }
        let extension = key
            .strip_prefix("ext.")
            .and_then(|k| k.split_once('.'))
            .is_some_and(|(ns, name)| !ns.is_empty() && !name.is_empty());
        let mut size = key.len();
        for (field, max) in [(&self.unit, 32), (&self.text, 4096), (&self.turn_id, 128)] {
            if let Some(s) = field {
                if s.len() > 4 * max || s.chars().count() > max || !eligible(s) {
                    return None;
                }
                size += s.len();
            }
        }
        if self.kind == "metric" {
            if !extension
                && !["usage.", "context.", "rate.", "turn.", "latency."]
                    .iter()
                    .any(|p| key.starts_with(p) && key.len() > p.len())
            {
                return None;
            }
            if key == "context.state"
                || !self.value?.is_finite()
                || self.unit.is_none()
                || !matches!(
                    self.source.as_deref()?,
                    "native" | "calculated" | "estimated"
                )
                || self.window_ms.is_some_and(|n| !(1..=MAX).contains(&n))
            {
                return None;
            }
            match (self.scope.as_deref()?, self.turn_id.as_deref()) {
                ("turn", Some(id)) if crate::sessions::key(id) => (),
                ("binding" | "session", None) => (),
                _ => return None,
            }
        } else {
            let compression = key == "context.state"
                && self.kind == "status"
                && self.text.as_deref() == Some("compressing");
            if !(extension || compression)
                || !matches!(
                    self.kind.as_str(),
                    "status" | "badge" | "widget" | "panel" | "progress" | "notification"
                )
                || self.text.is_none()
                || self.value.is_some()
                || self.source.is_some()
                || self.scope.is_some()
                || self.unit.is_some()
                || self.turn_id.is_some()
                || self.window_ms.is_some()
            {
                return None;
            }
        }
        Some(size)
    }
}

// Independently screen the same known credential and control shapes as the
// sender. This is a defensive check, not a guarantee about free-form text.
fn eligible(text: &str) -> bool {
    if text.trim().is_empty() || text.chars().any(|c|
        (c.is_control() && !matches!(c,'\n'|'\t')) ||
        matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{206f}')){
        return false;
    }
    // The platform uses a hex device ID and an opaque hex value separated
    // by a dot. Match the complete shape even inside other text.
    if text.as_bytes().windows(97).any(|s| {
        s[32] == b'.'
            && s[..32].iter().all(u8::is_ascii_hexdigit)
            && s[33..].iter().all(u8::is_ascii_hexdigit)
    }) {
        return false;
    }
    let normalized: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-' | '"' | '\''))
        .flat_map(char::to_lowercase)
        .collect();
    ![
        "authorization",
        "bearer",
        "yiwosession",
        "yiworefresh",
        "yiwopre=",
        "cookie:",
        "cookie=",
        "password",
        "credential",
        "sessionid=",
        "sessionid:",
        "passwd",
        "privatekey",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "secret",
        "token:",
        "token=",
        "<|",
        "<system",
        "[inst]",
        "<tool",
        "<function",
        "system:",
    ]
    .iter()
    .any(|marker| normalized.contains(marker))
        && !text
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '/' | '+'))
            .any(|v| {
                v.len() >= 24
                    && (v.starts_with("sk-")
                        || v.starts_with("gh")
                        || v.starts_with("eyJ")
                        || v.chars().any(|c| c.is_ascii_uppercase())
                            && v.chars().any(|c| c.is_ascii_digit())
                            && v.chars().any(|c| c.is_ascii_lowercase()))
            })
}

// Only completed, attributed counters can enter the activity window.
// A malformed optional group cannot replace or supplement the live view.
pub(crate) fn historical_usage(
    raw: &serde_json::Value,
    binding: &str,
    turn: &str,
) -> Option<String> {
    if raw.as_object()?.len() != 2 || raw["bindingId"] != binding {
        return None;
    }
    let rows = raw["items"].as_array()?;
    if rows.len() > 32 || !rows.iter().all(serde_json::Value::is_object) {
        return None;
    }
    let Ok(items) = serde_json::from_value::<Vec<Item>>(raw["items"].clone()) else {
        return None;
    };
    let mut seen = HashSet::new();
    let mut parts = Vec::new();
    for item in &items {
        item.checked_size()?;
        let (key, scope, id) = item.identity();
        let name = key.strip_prefix("usage.")?;
        let value = item.value?;
        let unit = item.unit.as_deref()?;
        let source = item.source.as_deref()?;
        if !seen.insert(item.identity())
            || item.text.is_some()
            || item.window_ms.is_some()
            || value < 0.
            || !(scope == "binding" || (scope == "turn" && id == Some(turn)))
        {
            return None;
        }
        if name == "cost" {
            if unit.len() != 3 || !unit.bytes().all(|c| c.is_ascii_uppercase()) {
                return None;
            }
        } else if unit != "tokens" || value.fract() != 0. || value > MAX as f64 {
            return None;
        }
        parts.push(format!("{name} {scope} {value} {unit} {source}"));
    }
    Some(parts.join("  "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn fixture() -> Value {
        json!({"version":1,"kind":"display","type":"display.updated","sessionId":"s","bindingId":"b","serial":17,"throughSeq":42,
        "items":[{"kind":"widget","key":"ext.new.note","text":"Next\nline"},
        {"kind":"metric","key":"rate.output","scope":"turn","turnId":"t","value":42.0,"unit":"tokens/s","windowMs":2000,"source":"calculated"}]})
    }
    fn valid(data: Value) -> bool {
        serde_json::from_value::<View>(data).is_ok_and(|v| v.matches("s", "b", 42))
    }
    #[test]
    fn versioned_adapter_readings() {
        let samples: Value = serde_json::from_str(include_str!(
            "../../protocol/tests/fixtures/adapter-views-v1.json"
        ))
        .unwrap();
        let mut state: Snapshot = serde_json::from_str::<Value>(include_str!(
            "../../protocol/tests/fixtures/events-v1.json"
        ))
        .and_then(|mut v| serde_json::from_value(v["snapshot"].take()))
        .unwrap();
        for sample in samples.as_object().unwrap().values() {
            let data = json!({"display":{"version":1,"kind":"display","type":"display.updated",
                "sessionId":"ses_1","bindingId":"b_1","throughSeq":44,"serial":1,"items":sample["items"]}});
            let bytes = serde_json::to_vec(&data).unwrap();
            let view = View::snapshot(&bytes, &state).unwrap();
            assert!(json!(view.items) == sample["items"]);
            assert!(!view.matches("ses_1", "b_2", 44));
            state.through_seq += 1;
            assert!(View::snapshot(&bytes, &state).is_none());
            state.through_seq -= 1;
        }
    }
    #[test]
    fn historical_usage_pins_the_original_scope() {
        let row = json!({"kind":"metric","key":"usage.cost","unit":"USD","scope":"turn","turnId":"t","source":"native","value":0});
        let data = json!({"bindingId":"b","items":[row]});
        assert_eq!(
            historical_usage(&data, "b", "t").as_deref(),
            Some("cost turn 0 USD native")
        );
        assert!(historical_usage(&data, "new", "t").is_none());
        assert!(historical_usage(&data, "b", "next").is_none());
        for rows in [
            json!([row, row]),
            json!([row,{"key":"ext.mock.note","kind":"widget","text":"private"}]),
        ] {
            assert!(historical_usage(&json!({"bindingId":"b","items":rows}), "b", "t").is_none());
        }
    }

    #[test]
    fn display_checks_identity_provenance_and_limits() {
        assert!(valid(fixture()));
        for (field, bad) in [
            ("bindingId", json!("old")),
            ("sessionId", json!("other")),
            ("throughSeq", json!(41)),
            ("serial", json!(0)),
            ("unexpected", json!(true)),
            ("contextCoverage", json!("complete")),
        ] {
            let mut v = fixture();
            v[field] = bad;
            assert!(!valid(v));
        }
        for (field, bad) in [
            ("unit", json!("\u{1b}[1m")),
            ("text", json!("token=fixture")),
            ("source", json!("plugin")),
            ("turnId", json!("\u{202e}")),
            ("windowMs", Value::Null),
        ] {
            let mut v = fixture();
            v["items"][1][field] = bad;
            assert!(!valid(v));
        }
        let mut v = fixture();
        v["items"][1] = json!({"kind":"status","key":"ext.new.note","text":"collision"});
        assert!(!valid(v));
        for (count, len) in [(129, 1), (16, 4096), (1, 4097)] {
            let mut v = fixture();
            v["items"]=Value::Array((0..count).map(|i|json!({"kind":"panel","key":format!("ext.new.{i}"),"text":"x".repeat(len)})).collect());
            assert!(!valid(v));
        }
    }
}
