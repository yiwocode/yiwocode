//! Explicit local download of the visible conversation. The service selects
//! the native history and the client alone selects its destination.
use serde::{Deserialize, Serialize};

/// A format selected by the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// A standalone native viewer.
    Html,
    /// The current conversation branch in native JSON Lines form.
    Jsonl,
}

impl Format {
    /// Fixed basename suffix for the downloaded copy.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Jsonl => "jsonl",
        }
    }
}

/// Scope of one user-initiated export, rechecked before release.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// Binding presented in the current private session.
    pub binding_id: String,
    /// Exact session revision the owner selected.
    pub expected_revision: i64,
    /// Rendering to download.
    pub format: Format,
}

/// A single response stays below the standard 4 MiB JSON response limit.
pub const MAX_BYTES: usize = 3 * 1024 * 1024 - 1024;

#[test]
fn export_never_accepts_a_destination_or_an_unlisted_format() {
    let mut request = serde_json::json!({"bindingId":"b","expectedRevision":2,"format":"html"});
    let decode = |value| serde_json::from_value::<Request>(value);
    assert_eq!(decode(request.clone()).unwrap().format.extension(), "html");
    request["format"] = "jsonl".into();
    assert_eq!(decode(request.clone()).unwrap().format.extension(), "jsonl");
    request["output"] = "/tmp".into();
    assert!(decode(request).is_err());
    assert!(serde_json::from_str::<Format>("\"other\"").is_err());
}
