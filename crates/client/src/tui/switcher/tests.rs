//! Synthetic authorized rows. No provider, filesystem or credential access.
use super::*;
use crate::{Connections, Target};
use crossterm::event::KeyEvent;
use serde_json::json;

fn summary(id: u32, title: &str, activity: Option<&str>, last: u64) -> Summary {
    serde_json::from_value(json!({
        "id":format!("{id:032x}"), "workspaceId":"1".repeat(32),
        "title":title, "revision":1, "lastSeq":last, "state":"active", "activity":activity,
        "profileId":"rpi", "profileRevision":1, "model":"local/fake"
    }))
    .unwrap()
}

fn book() -> Connections {
    let mut book = Connections::default();
    let target = Target::new("local", "http://127.0.0.1:88", &"b".repeat(32), "tester").unwrap();
    let identity = target.identity();
    book.add(target).unwrap();
    book.select("local", &identity).unwrap();
    book
}

fn load(picker: &mut Switcher, session: &mut Session<'_>, items: Vec<Summary>) {
    let ws = "1".repeat(32);
    let names = HashMap::from([(ws.clone(), "Atlas".into())]);
    picker.branches.insert(ws, Some("fix/cache".into()));
    super::reconcile(session, &items);
    picker.replace(
        picker.previous(),
        items,
        &names,
        session,
        &format!("{:032x}", 1),
    );
}

fn key(picker: &mut Switcher, code: Key) -> Choice {
    picker.input(&Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn render(picker: &Switcher, width: usize, height: usize) -> Vec<String> {
    let mut frame = Frame {
        width,
        height,
        rows: vec![],
        title: String::new(),
        keys: String::new(),
    };
    picker.render(&mut frame);
    assert!(frame.rows.len() <= height);
    assert!(frame.rows.iter().all(|s| s.width() <= width));
    frame.rows
}

#[test]
fn search_and_filters_combine_without_activating_paste_or_repeated_enter() {
    let mut book = book();
    let mut session = book.session(&"b".repeat(32), "tester").unwrap();
    let mut picker = Switcher::default();
    let items = |seq| {
        vec![
            summary(1, "Current", None, 4),
            summary(2, "修复缓存", Some("running"), seq),
            summary(3, "Read logs", Some("waiting_input"), 3),
            summary(4, "Approval", Some("waiting_approval"), 6),
            summary(5, "Other", Some("unknown"), 1),
        ]
    };
    load(&mut picker, &mut session, items(1));
    assert!(!picker.rows.iter().any(|r| r.unread));
    load(&mut picker, &mut session, items(2));
    for (term, count) in [(" ATLas", 5), ("FIX/cache", 5), ("修复", 1), ("none", 0)] {
        for c in term.chars() {
            key(&mut picker, Key::Char(c));
        }
        assert_eq!(picker.matches.len(), count);
        picker.input(&Event::Key(KeyEvent::new(
            Key::Char('u'),
            KeyModifiers::CONTROL,
        )));
    }
    key(&mut picker, Key::Tab);
    assert_eq!(picker.matches.len(), 1);
    assert!(matches!(key(&mut picker,Key::Enter),Choice::Open(sid) if sid==format!("{:032x}",2)));
    key(&mut picker, Key::Tab);
    assert_eq!(picker.matches.len(), 2);
    key(&mut picker, Key::Char('L'));
    assert_eq!(picker.matches.len(), 2);
    key(&mut picker, Key::Char('o'));
    assert_eq!(picker.matches.len(), 1);
    key(&mut picker, Key::Tab);
    assert_eq!(picker.matches.len(), 0);
    assert!(matches!(key(&mut picker, Key::Enter), Choice::Stay));
    for _ in 0..2 {
        key(&mut picker, Key::Backspace);
    }
    assert_eq!(picker.matches.len(), 1);
    assert!(matches!(
        picker.input(&Event::Paste("y\r\n".into())),
        Choice::Stay
    ));
    let repeat = KeyEvent::new_with_kind(Key::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    assert!(matches!(picker.input(&Event::Key(repeat)), Choice::Stay));
    assert!(matches!(key(&mut picker, Key::Esc), Choice::Cancel));
    key(&mut picker, Key::Tab);
    key(&mut picker, Key::End);
    assert!(matches!(key(&mut picker, Key::Enter), Choice::New));
}

#[test]
fn selection_survives_reorder_and_cannot_silently_follow_a_revoked_row() {
    let mut book = book();
    let mut session = book.session(&"b".repeat(32), "tester").unwrap();
    let mut picker = Switcher::default();
    let first = || summary(1, "First", None, 4);
    let other = || summary(3, "Other", Some("running"), 1);
    load(
        &mut picker,
        &mut session,
        vec![first(), summary(2, "Private", None, 1), other()],
    );
    key(&mut picker, Key::Down);
    load(
        &mut picker,
        &mut session,
        vec![
            first(),
            summary(2, "Private", Some("waiting_input"), 2),
            other(),
        ],
    );
    assert!(matches!(key(&mut picker,Key::Enter),Choice::Open(sid) if sid==format!("{:032x}",2)));
    for _ in 0..2 {
        load(&mut picker, &mut session, vec![first(), other()]);
        assert!(!render(&picker, 77, 10).join(" ").contains("Private"));
        assert!(matches!(key(&mut picker, Key::Enter), Choice::Stay));
    }
    key(&mut picker, Key::Down);
    assert!(matches!(key(&mut picker, Key::Enter), Choice::Open(_)));
    // The same picker opens from Home with no current session. A temporary
    // empty listing cannot let Enter activate a subsequently added session.
    load(&mut picker, &mut session, vec![]);
    load(&mut picker, &mut session, vec![first()]);
    assert!(matches!(key(&mut picker, Key::Enter), Choice::Stay));
}

#[test]
fn duplicate_titles_and_prefixes_stay_distinct_in_narrow_and_wide_views() {
    let mut book = book();
    let mut session = book.session(&"b".repeat(32), "tester").unwrap();
    let mut picker = Switcher::default();
    let title = "中文👩‍💻e\u{301}".repeat(16);
    load(
        &mut picker,
        &mut session,
        (2..20).map(|i| summary(i, &title, None, 1)).collect(),
    );
    for (width, height) in [(117, 20), (77, 12), (38, 4), (0, 0), (12, 1)] {
        let rows = render(&picker, width, height);
        if height >= 4 {
            assert_ne!(rows[1].get(2..), rows[2].get(2..));
            assert!(rows[1].contains("中文"));
        }
    }
    for c in "👩‍💻".chars() {
        key(&mut picker, Key::Char(c));
    }
    key(&mut picker, Key::Backspace);
    assert!(picker.query.is_empty());
}

#[test]
fn completed_room_leaves_running_filter_without_redirecting_enter() {
    let mut book = book();
    let mut session = book.session(&"b".repeat(32), "tester").unwrap();
    let mut picker = Switcher::default();
    load(
        &mut picker,
        &mut session,
        vec![
            summary(1, "Current", Some("running"), 4),
            summary(2, "Other", Some("running"), 1),
        ],
    );
    key(&mut picker, Key::Tab);
    key(&mut picker, Key::End);
    picker.sync_current(None, true);
    assert_eq!(picker.matches.len(), 1);
    assert!(matches!(key(&mut picker, Key::Enter), Choice::Stay));
}

#[test]
fn temporary_downgrade_never_restores_private_editor_data() {
    let mut book = book();
    let mut session = book.session(&"b".repeat(32), "tester").unwrap();
    let mut picker = Switcher::default();
    let sid = format!("{:032x}", 2);
    let allowed = format!("{:032x}", 1);
    session.view("", &sid).draft = "private".into();
    session.position(&sid).review = Some((Query::root(), 1, 2));
    session.position(&sid).anchor = Some("item".into());
    session.position(&sid).display.hidden.push(7);
    session.view("", &allowed).draft = "keep".into();
    let restricted = serde_json::from_value(json!({
        "id":sid,"workspaceId":"1".repeat(32), "title":"Restricted",
        "revision":1, "lastSeq":2, "state":"active"
    }))
    .unwrap();
    load(
        &mut picker,
        &mut session,
        vec![summary(1, "Other", None, 0), restricted],
    );
    assert!(!session.has_draft(&sid));
    assert!(session.position(&sid).review.is_none());
    assert_eq!(session.position(&sid).anchor.as_deref(), Some("item"));
    assert_eq!(session.position(&sid).display.hidden, [7]);
    assert!(session.has_draft(&allowed));
    load(
        &mut picker,
        &mut session,
        vec![summary(2, "Active", None, 2)],
    );
    assert!(!session.has_draft(&sid));
    assert!(!session.has_draft(&allowed));
}
