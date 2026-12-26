//! Bound native command output and admit only unambiguous workspace paths.
use std::path::Path;
use zeroize::Zeroizing;
pub(crate) fn display(text: &str, cwd: &str) -> String {
    let redacted = Zeroizing::new(text.replace(cwd, "."));
    let mut output = String::new();
    for ch in redacted.chars() {
        if output.len() >= 16000 {
            output.push_str("\n[output truncated]");
            break;
        }
        if ch == '\n' || crate::domain::native::safe_label(ch.encode_utf8(&mut [0; 4])) {
            output.push(ch);
        } else {
            output.extend(ch.escape_unicode());
        }
    }
    output
}

pub(crate) fn checked_path(path: &str, cwd: &str) -> Option<String> {
    let root = Path::new(cwd);
    let input = Path::new(path);
    let rel = input
        .strip_prefix(root)
        .ok()?
        .to_str()?
        .replace(std::path::MAIN_SEPARATOR, "/");
    (root.join(&rel).as_os_str() == input.as_os_str()
        && crate::domain::workspace::valid_path(&rel)
        && crate::domain::native::safe_label(&rel)
        && rel.split('/').all(|v| !v.starts_with('.') && v.trim() == v))
    .then_some(rel)
}
