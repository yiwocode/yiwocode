//! Combine verified postimages across a single native turn.
use zeroize::Zeroizing;

pub(crate) struct Image {
    pub path: String,
    pub before: Option<Zeroizing<String>>,
    pub after: Option<Zeroizing<String>>,
}

#[derive(Default)]
pub(crate) struct Report {
    files: Vec<Image>,
    partial: bool,
}

impl Report {
    /// A discontinuous or incomplete edit history cannot authorize restoration.
    pub(crate) fn continuous(&self) -> Option<&[Image]> {
        (!self.partial && !self.files.is_empty()).then_some(self.files.as_slice())
    }
    // Keep a single original and latest verified image per path. Do not
    // attribute an intervening external write to the native tool.
    pub(crate) fn record(&mut self, mut file: Image) -> Option<String> {
        file.after.as_ref()?;
        if let Some(index) = self.files.iter().position(|f| f.path == file.path) {
            let first = self.files.remove(index);
            if first.after == file.before {
                file.before = first.before;
            } else {
                self.partial = true;
            }
        }
        let size = |f: &Image| {
            f.before.as_ref().map_or(0, |t| t.len()) + f.after.as_ref().map_or(0, |t| t.len())
        };
        if self.files.iter().map(size).sum::<usize>() + size(&file) <= 1024 * 1024 {
            self.files.push(file);
        } else {
            self.partial = true;
        }
        let mut out = String::new();
        let mut partial = self.partial;
        for f in &self.files {
            if f.before == f.after {
                continue;
            }
            if let Some(patch) = diff(
                &f.path,
                f.before.as_deref().map(String::as_str),
                f.after.as_deref()?,
                true,
            ) && out.len() + patch.len() <= 32768 - 128
            {
                out.push_str(&patch);
            } else {
                partial = true;
            }
        }
        if partial {
            out.insert_str(0, "Partial change report. Review all worktree changes.\n");
        }
        Some(out)
    }
}

// One zero-context hunk spanning all changed lines. A truncated patch must
// never masquerade as the complete review or be applied to a different file.
pub(crate) fn diff(path: &str, old: Option<&str>, new: &str, report: bool) -> Option<String> {
    let source = if old.is_some() {
        format!("a/{path}")
    } else {
        "/dev/null".to_owned()
    };
    let a: Vec<_> = old.unwrap_or("").split_inclusive('\n').collect();
    let b: Vec<_> = new.split_inclusive('\n').collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a = &a[prefix..a.len() - suffix];
    let b = &b[prefix..b.len() - suffix];
    let range = |n: usize| format!("{},{}", prefix + usize::from(n != 0), n);
    // Match Git's postimage for review. Only a binding-scoped context
    // version authorizes sending the selected lines.
    let blob = |text: &str| {
        use sha1::{Digest, Sha1};
        data_encoding::HEXLOWER.encode(
            &Sha1::new()
                .chain_update(format!("blob {}\0", text.len()))
                .chain_update(text.as_bytes())
                .finalize(),
        )
    };
    let from = old.map(blob).unwrap_or_else(|| "0".repeat(40));
    let to = blob(new);
    let index = if report {
        format!("index {from}..{to}\n")
    } else {
        String::new()
    };
    let mut out = format!(
        "diff --git a/{path} b/{path}\n{index}--- {source}\n+++ b/{path}\n@@ -{} +{} @@\n",
        range(a.len()),
        range(b.len())
    );
    for (sign, rows) in [('-', a), ('+', b)] {
        for row in rows {
            out.push(sign);
            out.push_str(row);
            if !row.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
            if out.len() > if report { 15100 } else { 15000 } {
                return None;
            }
        }
    }
    Some(out)
}

#[test]
fn reports_combine_edits_and_expose_discontinuities_and_overflow() {
    let file = |path: &str, old: &str, new: &str| Image {
        path: path.into(),
        before: Some(Zeroizing::new(old.into())),
        after: Some(Zeroizing::new(new.into())),
    };
    let mut report = Report::default();
    report.record(file("src/a", "first", "second"));
    let final_patch = report.record(file("src/a", "second", "third")).unwrap();
    assert_eq!(final_patch.matches("diff --git").count(), 1);
    assert!(
        final_patch.contains("-first")
            && final_patch.contains("+third")
            && !final_patch.contains("second")
    );
    let partial = report.record(file("src/a", "external", "last")).unwrap();
    assert!(
        partial.starts_with("Partial")
            && partial.contains("-external")
            && !partial.contains("-first")
    );
    let mut report = Report::default();
    let large = "x".repeat(12000);
    for name in ["a", "b"] {
        report.record(file(name, "", &large));
    }
    let overflow = report.record(file("c", "", &large)).unwrap();
    assert!(
        overflow.starts_with("Partial")
            && overflow.contains("diff --git a/a")
            && overflow.len() <= 32768
    );
}
