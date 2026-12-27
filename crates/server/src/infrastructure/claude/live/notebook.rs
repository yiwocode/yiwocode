//! Check exactly one native Jupyter cell change. Claude rewrites JSON
//! formatting and assigns a random ID on insertion. Compare parsed content
//! to the approved operation and disk bytes to the native receipt.
use super::{Value, Zeroizing};
use serde::Serialize;
use serde_json::json;
use std::fmt::Write;

fn valid_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

// Native JSON uses JavaScript numbers. Refuse integers it cannot preserve,
// including in cells that are not being changed.
fn normalize(value: &mut Value) -> Option<()> {
    match value {
        Value::Array(items) => items.iter_mut().try_for_each(normalize)?,
        Value::Object(fields) => fields.values_mut().try_for_each(normalize)?,
        Value::Number(n) => {
            let number = n.as_f64()?;
            if number.abs() >= 9_007_199_254_740_992.0 {
                return None;
            }
            if number.fract() == 0.0 {
                *n = (number as i64).into()
            }
        }
        _ => {}
    }
    Some(())
}

// The native result contains both JSON files as escaped strings, plus
// source excerpts, language, paths, a tool message and the outer envelope.
// Keep each escaped image under 48 KiB and leave 160 KiB for the rest.
const IMAGE_LIMIT: usize = 48 * 1024;
fn fits(text: &str, extra: usize) -> bool {
    text.len() <= IMAGE_LIMIT
        && super::files::display(text)
        && text.len()
            + extra
            + text
                .bytes()
                .filter(|b| matches!(b, b'"' | b'\\' | b'\n' | b'\t'))
                .count()
            <= IMAGE_LIMIT
}

fn fractions(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.iter().map(fractions).sum(),
        Value::Object(fields) => fields.values().map(fractions).sum(),
        Value::Number(n) => usize::from(n.is_f64()),
        _ => 0,
    }
}

fn fits_rewrite(expected: &Value) -> Option<()> {
    // 2.1.353 serializes with one-space indentation and a final newline.
    // Reserve one extra byte for an eight-character ID replacing "pending".
    // Key order cannot change size. Allow for differing decimal notation.
    let mut buffer = Zeroizing::new(vec![0u8; IMAGE_LIMIT]);
    let mut writer = buffer.as_mut_slice();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    expected
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut writer,
            fmt,
        ))
        .ok()?;
    let used = IMAGE_LIMIT - writer.len();
    fits(
        std::str::from_utf8(&buffer[..used]).ok()?,
        3 + 32 * fractions(expected),
    )
    .then_some(())
}

fn parse(text: &str) -> Option<Value> {
    if text.len() > crate::domain::attachments::MAX_BYTES {
        return None;
    }
    let mut value = yiwocode_protocol::checked_json(text.as_bytes()).ok()?;
    normalize(&mut value)?;
    (value["nbformat"] == 4 && value["nbformat_minor"].is_u64() && value["metadata"].is_object())
        .then_some(value)
}

// Claude accepts both literal IDs and positional aliases. Never authorize
// a name that could identify a different cell through either convention.
fn position(cells: &[Value], id: &str) -> Option<usize> {
    let mut candidates = cells
        .iter()
        .enumerate()
        .filter(|(i, cell)| cell["id"] == id || format!("cell-{i}") == id);
    let (index, _) = candidates.next()?;
    candidates.next().is_none().then_some(index)
}

fn change(before: &str, input: &Value, insert_id: Option<&str>) -> Option<(Value, String)> {
    let mut expected = parse(before)?;
    let numbered = expected["nbformat_minor"].as_u64()? < 5;
    let cells = expected["cells"].as_array_mut()?;
    let mut ids = std::collections::BTreeSet::new();
    for cell in cells.iter() {
        if !cell.is_object() {
            return None;
        }
        let Some(id) = cell.get("id") else { continue };
        let id = id.as_str()?;
        if !valid_id(id) || !ids.insert(id.to_owned()) {
            return None;
        }
    }
    if !input.as_object()?.keys().all(|key| {
        matches!(
            key.as_str(),
            "notebook_path" | "new_source" | "edit_mode" | "cell_type" | "cell_id"
        )
    }) {
        return None;
    }
    let text = input["new_source"].as_str()?;
    if !super::files::display(text) {
        return None;
    }
    let mode = input
        .get("edit_mode")
        .map_or(Some("replace"), Value::as_str)?;
    let id = input.get("cell_id").map_or(Some(""), Value::as_str)?;
    let mut detail = String::new();
    let index = if id.is_empty() && input.get("cell_id").is_none() && mode == "insert" {
        0
    } else {
        position(cells, id)? + usize::from(mode == "insert")
    };
    let mut cell = if mode == "insert" && numbered {
        if insert_id.is_some_and(|id| id != format!("cell-{index}")) {
            return None;
        }
        json!({"metadata":{}})
    } else if mode == "insert" {
        let new_id = insert_id.unwrap_or("pending");
        if insert_id.is_some()
            && (new_id.len() != 8
                || !new_id.bytes().all(|b| b.is_ascii_hexdigit())
                || ids.contains(new_id))
        {
            return None;
        }
        json!({"metadata":{},"id":new_id})
    } else {
        let cell = cells.get(index)?.clone();
        if !matches!(cell["cell_type"].as_str(), Some("markdown" | "code")) {
            return None;
        }
        writeln!(
            detail,
            "Previous cell · {}",
            serde_json::to_string(&cell).ok()?
        )
        .ok()?;
        cell
    };
    if mode == "delete" {
        if !text.is_empty()
            || input
                .get("cell_type")
                .is_some_and(|v| v != &cell["cell_type"])
        {
            return None;
        }
        cells.remove(index);
    } else {
        let kind = input
            .get("cell_type")
            .unwrap_or(&cell["cell_type"])
            .as_str()?
            .to_owned();
        match kind.as_str() {
            "code" => {
                cell["outputs"] = json!([]);
                cell["execution_count"] = Value::Null;
            }
            "markdown" => {
                let obj = cell.as_object_mut()?;
                obj.remove("outputs");
                obj.remove("execution_count");
            }
            _ => return None,
        }
        cell["source"] = json!(text);
        cell["cell_type"] = json!(kind);
        writeln!(detail, "New cell · {}", serde_json::to_string(&cell).ok()?).ok()?;
        match mode {
            "replace" if cells[index] != cell => cells[index] = cell,
            "insert" => cells.insert(index, cell),
            _ => return None,
        }
    }
    if !super::files::display(&detail) {
        return None;
    }
    let suffix = if matches!(mode, "insert" | "delete")
        && (numbered || cells.iter().any(|c| c.get("id").is_none()))
    {
        " · Positional cell IDs may change"
    } else if mode == "insert" {
        " · Claude assigns the new ID"
    } else {
        ""
    };
    Some((
        expected,
        format!(
            "{mode} · cell {}{suffix} · Reformat notebook JSON\n{detail}",
            index + 1
        ),
    ))
}
pub(super) fn preview(before: &str, input: &Value) -> Option<String> {
    if !fits(before, 0) {
        return None;
    }
    let (expected, detail) = change(before, input, None)?;
    fits_rewrite(&expected)?;
    Some(detail)
}
pub(super) fn receipt(before: &str, input: &Value, result: &Value) -> Option<Zeroizing<String>> {
    let mode = input
        .get("edit_mode")
        .map_or(Some("replace"), Value::as_str)?;
    let id = result["cell_id"].as_str()?;
    let updated = result["updated_file"].as_str()?;
    if result["original_file"] != before
        || result["edit_mode"] != mode
        || result["notebook_path"] != input["notebook_path"]
        || result["error"] != ""
        || result["new_source"] != input["new_source"]
        || (mode != "insert" && input["cell_id"] != id)
        || !super::files::display(updated)
    {
        return None;
    }
    let (expected, _) = change(before, input, Some(id))?;
    (parse(updated)? == expected).then(|| Zeroizing::new(updated.to_owned()))
}

#[test]
fn notebook_only_confirms_the_approved_cell_and_verbatim_receipt() {
    let before = json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[
        {"id":"a","cell_type":"code","source":["total=0"],"metadata":{},"execution_count":1,"outputs":[]},
        {"id":"b","cell_type":"markdown","source":"unchanged","metadata":{}}
    ]});
    let original = before.to_string();
    let input = json!({"notebook_path":"/repo/report.ipynb","new_source":"total=3","cell_id":"a"});
    let mut expected = before.clone();
    expected["cells"][0]["source"] = json!("total=3");
    expected["cells"][0]["execution_count"] = Value::Null;
    let updated = expected.to_string();
    let result = json!({"original_file":original,"updated_file":updated,"error":"","cell_id":"a","new_source":"total=3","edit_mode":"replace","cell_type":"code","notebook_path":"/repo/report.ipynb"});
    let detail = preview(&original, &input).unwrap();
    assert!(
        detail.contains("total=3") && detail.contains("total=0") && !detail.contains("unchanged")
    );
    assert_eq!(
        receipt(&original, &input, &result).unwrap().as_str(),
        updated
    );
    expected["cells"][1]["source"] = json!("something else");
    for (key, value) in [
        ("cell_id", "b"),
        ("error", "skipped"),
        ("original_file", "{}"),
        ("edit_mode", "insert"),
        ("updated_file", &expected.to_string()),
        ("notebook_path", "/repo/other.ipynb"),
        ("new_source", "total=4"),
    ] {
        let mut altered = result.clone();
        altered[key] = json!(value);
        assert!(receipt(&original, &input, &altered).is_none());
    }
    for (key, value) in [
        ("extra", "x"),
        ("edit_mode", "delete"),
        ("cell_id", "other"),
        ("new_source", "bad\u{202e}"),
    ] {
        let mut altered = input.clone();
        altered[key] = json!(value);
        assert!(preview(&original, &altered).is_none());
    }
    let mut ambiguous = before.clone();
    ambiguous["cells"][1]["id"] = json!("a");
    assert!(preview(&ambiguous.to_string(), &input).is_none());
}

#[test]
fn notebook_insertion_binds_the_generated_id_and_deletion_preserves_others() {
    let before=json!({"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"first","metadata":{},"cell_type":"markdown","source":"keep"}]}).to_string();
    let input = json!({"notebook_path":"/repo/report.ipynb","edit_mode":"insert","cell_type":"markdown","new_source":"temporary","cell_id":"first"});
    assert!(change(&before, &input, Some("first")).is_none());
    assert!(change(&before, &input, Some("not-a-cell")).is_none());
    let (expected, _) = change(&before, &input, Some("a1b2c3d4")).unwrap();
    assert_eq!(expected["cells"][1]["id"], "a1b2c3d4");
    let delete = json!({"notebook_path":"/repo/report.ipynb","edit_mode":"delete","new_source":"","cell_id":"a1b2c3d4"});
    assert_eq!(
        change(&expected.to_string(), &delete, None)
            .unwrap()
            .0
            .to_string(),
        before
    );
}

#[test]
fn notebook_positional_ids_must_be_unambiguous() {
    let mut before = json!({"nbformat":4,"nbformat_minor":4,"metadata":{},"cells":[{"metadata":{},"cell_type":"markdown","source":"keep"}]});
    let input = json!({"notebook_path":"/repo/report.ipynb","edit_mode":"insert","cell_type":"markdown","new_source":"temporary","cell_id":"cell-0"});
    let (expected, _) = change(&before.to_string(), &input, Some("cell-1")).unwrap();
    assert!(expected["cells"][1].get("id").is_none());
    assert!(change(&before.to_string(), &input, Some("cell-0")).is_none());
    before["nbformat_minor"] = json!(5);
    before["cells"][0]["id"] = json!("intro");
    assert!(change(&before.to_string(), &input, Some("a1b2c3d4")).is_some());
    before["cells"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"cell-0","metadata":{},"cell_type":"markdown","source":"second"}));
    assert!(change(&before.to_string(), &input, Some("a1b2c3d4")).is_none());
}

#[test]
fn notebook_preview_checks_decoded_fields_before_display() {
    let input = json!({"notebook_path":"/repo/report.ipynb","new_source":"fix","cell_id":"a"});
    let raw = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"a","cell_type":"markdown","source":"bad\u202e","metadata":{}}]}"#;
    assert!(preview(raw, &input).is_none());
    let large = raw
        .replace("bad\\u202e", "ok")
        .replace("\"metadata\":{}", "\"metadata\":{\"n\":9007199254740993}");
    assert!(preview(&large, &input).is_none());
}

#[test]
fn notebook_preflights_unrelated_metadata_and_the_complete_wire_budget() {
    let mut doc = json!({"nbformat":4,"nbformat_minor":5,"metadata":{"opacity":1.0},"cells":[{"id":"a","cell_type":"markdown","metadata":{},"source":"original"}]});
    let input = json!({"notebook_path":"/repo/report.ipynb","new_source":"fixed","cell_id":"a"});
    let (expected, _) = change(&doc.to_string(), &input, None).unwrap();
    assert_eq!(expected["metadata"]["opacity"], json!(1));
    let hidden = doc.to_string().replace("1.0", "\"\\u202e\"");
    assert!(preview(&hidden, &input).is_none());
    for text in [
        "x".repeat(140_000),
        "x".repeat(251_000),
        "\n".repeat(21_000),
    ] {
        doc["metadata"]["data"] = json!(text);
        assert!(preview(&doc.to_string(), &input).is_none());
    }
    doc["metadata"]["data"] = json!("x".repeat(42_000));
    let insertion = json!({"notebook_path":"/repo/report.ipynb","new_source":"x".repeat(12000),"cell_id":"a","edit_mode":"insert","cell_type":"code"});
    assert!(preview(&doc.to_string(), &insertion).is_none());
}
