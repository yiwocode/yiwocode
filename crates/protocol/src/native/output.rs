//! A closed object of required scalar fields. No schema references, executable
//! strings or arbitrary native options cross this boundary.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Public scalar output types.
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Scalar {
    /// A Unicode string.
    String,
    /// A boolean.
    Boolean,
    /// A losslessly representable JSON integer.
    Integer,
    /// A finite JSON number.
    Number,
}

/// The shape of one structured response.
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(transparent)]
pub struct Fields(BTreeMap<String, Scalar>);

impl Fields {
    /// Validate before recognition and again at dispatch.
    pub fn valid(&self) -> bool {
        (1..=16).contains(&self.0.len())
            && self.0.keys().all(|name| {
                (1..=32).contains(&name.len())
                    && name.as_bytes()[0].is_ascii_alphabetic()
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && !matches!(name.as_str(), "constructor" | "prototype")
            })
    }

    /// Reject partial or additional results, even on a successful native exit.
    pub fn accepts(&self, value: &Value) -> bool {
        self.valid()
            && value
                .as_object()
                .is_some_and(|map| map.len() == self.0.len())
            && self.0.iter().all(|(key, kind)| {
                let v = &value[key];
                match kind {
                    Scalar::Boolean => v.is_boolean(),
                    Scalar::Integer => v
                        .as_i64()
                        .is_some_and(|n| n.unsigned_abs() <= 9_007_199_254_740_991),
                    Scalar::Number => v.as_f64().is_some_and(f64::is_finite),
                    Scalar::String => v.is_string(),
                }
            })
    }

    /// Generate the provider-independent subset of JSON Schema.
    pub fn schema(&self) -> Value {
        let properties = self
            .0
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::json!({"type":v})))
            .collect::<serde_json::Map<_, _>>();
        serde_json::json!({"type":"object","properties":properties,
            "required":self.0.keys().collect::<Vec<_>>(),"additionalProperties":false})
    }
}

/// Parse the field specification. Preserve everything after one task separator.
pub fn parse(text: &str) -> Option<(Fields, &str)> {
    let (spec, prompt) = text
        .trim_start()
        .strip_prefix("/json ")?
        .split_once(char::is_whitespace)?;
    if prompt.trim().is_empty() {
        return None;
    }
    let mut names = BTreeMap::new();
    for row in spec.split(',') {
        let (name, ty) = row.split_once(':')?;
        let field = match ty {
            "string" => Scalar::String,
            "integer" => Scalar::Integer,
            "number" => Scalar::Number,
            "boolean" => Scalar::Boolean,
            _ => return None,
        };
        if names.insert(name.to_owned(), field).is_some() {
            return None;
        }
    }
    let fields = Fields(names);
    fields.valid().then_some((fields, prompt))
}

#[test]
fn structured_output_is_closed_and_preserves_the_task() {
    use serde_json::json;
    let (fields, prompt) = parse(" /json code:string,ok:boolean  结果\n  β").unwrap();
    assert_eq!(prompt, " 结果\n  β");
    assert!(fields.accepts(&json!({"ok":true,"code":"β"})));
    for value in [
        json!({"ok":true}),
        json!({"ok":"true","code":"β"}),
        json!({"ok":true,"code":"β","other":1}),
    ] {
        assert!(!fields.accepts(&value));
    }
    for text in [
        "/json code:string,code:boolean task",
        "/json code:string ",
        "/json a:array task",
        "/json ../x:string task",
    ] {
        assert!(parse(text).is_none());
    }
}
