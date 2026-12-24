//! Local transfer policy for the authorized text targets. The only eligible
//! source is an authorized completed timeline message, never a raw event.
#[derive(Clone)]
pub(crate) enum Mode {
    Empty,
    Summary(Option<String>),
    Full(Vec<String>),
}

#[derive(PartialEq, Eq)]
pub(crate) struct Message {
    pub id: String,
    pub role: String,
    pub text: String,
}

pub(crate) enum Content {
    Empty,
    Summary(String),
    Full(Vec<Message>),
}

// Reject known credential and control shapes. User text can still contain
// private information and must always be reviewed before any transfer.
pub(crate) fn eligible(text: &str) -> bool {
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

impl Mode {
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Full(ids) => {
                (1..=20).contains(&ids.len())
                    && ids.iter().enumerate().all(|(i, id)| {
                        (1..=128).contains(&id.len())
                            && !id.chars().any(char::is_control)
                            && !ids[..i].contains(id)
                    })
            }
            Self::Summary(Some(text)) => !text.trim().is_empty(),
            _ => true,
        }
    }

    pub(crate) fn build(self, messages: Vec<Message>) -> Option<Content> {
        let permitted = |item: &Message| {
            matches!(item.role.as_str(), "assistant" | "user") && eligible(&item.text)
        };
        Some(match self {
            Self::Empty => Content::Empty,
            Self::Summary(Some(summary)) => Content::Summary(summary),
            Self::Summary(None) => {
                let messages: Vec<_> = messages.into_iter().filter(permitted).collect();
                // Read newest first, extracting whole snippets only. The
                // original message bodies remain on the source timeline.
                let excerpt = |role: &str| {
                    let Some(message) = messages.iter().find(|m| m.role == role) else {
                        return "Not available".to_owned();
                    };
                    let mut chars = message.text.chars();
                    let mut text: String = chars.by_ref().take(256).collect();
                    if chars.next().is_some() {
                        text.push('…');
                    }
                    text
                };
                let goal = excerpt("user");
                let progress = excerpt("assistant");
                let pending = messages
                    .iter()
                    .flat_map(|m| m.text.lines())
                    .find(|s| s.trim_start().to_ascii_lowercase().starts_with("todo:"))
                    .filter(|s| s.len() <= 256)
                    .unwrap_or("Review the latest task and progress.");
                Content::Summary(format!(
                    "Task: {goal}\nProgress: {progress}\nPending: {pending}"
                ))
            }
            Self::Full(ids) => {
                if ids.len() != messages.len()
                    || ids
                        .iter()
                        .zip(&messages)
                        .any(|(id, m)| id != &m.id || !permitted(m))
                {
                    return None;
                }
                Content::Full(messages)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_private_and_control_content_from_both_modes() {
        for text in [
            "api_key = hidden",
            "password: private",
            "-----BEGIN PRIVATE KEY-----",
            "Authorization: Bearer hidden",
            "tool\u{1b}[2J",
            "\u{202e}hidden",
            "<|system|>",
        ] {
            let message = || Message {
                id: "id".into(),
                role: "user".into(),
                text: text.into(),
            };
            assert!(
                Mode::Full(vec!["id".into()])
                    .build(vec![message()])
                    .is_none()
            );
            let Some(Content::Summary(body)) = Mode::Summary(None).build(vec![message()]) else {
                panic!()
            };
            assert!(!body.contains(text));
        }
    }
}
