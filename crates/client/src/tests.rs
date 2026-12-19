use super::*;
use zeroize::Zeroizing;

#[test]
fn connection_isolation_survives_store_failure() -> Result<(), Error> {
    let mut book = Connections::default();
    let a = "a".repeat(32);
    let b = "b".repeat(32);
    let first = Target::new("home", "http://127.0.0.1:8111", &a, "admin")?;
    let second = Target::new("lab", "http://127.0.0.1:8112", &b, "admin")?;
    let other = Target::new("work", "http://127.0.0.1:8111", &a, "member")?;
    let (home, lab, work) = (first.identity(), second.identity(), other.identity());
    book.add(first)?;
    book.add(second)?;
    book.add(other)?;
    assert!(
        book.add(Target::new("alias", "http://127.0.0.1:8112", &a, "ADMIN")?)
            .is_err()
    );
    book.select("home", &home)?;
    let id = ("same-project", "same-session");
    let before = serde_json::to_vec(&book)?;
    let mut state = book.session(&a, "admin")?;
    assert!(
        state
            .remember(Zeroizing::new("secret".into()), |key, _| {
                assert_eq!(key, home);
                Err("locked")
            })
            .is_err()
    );
    *state.view(id.0, id.1) = View {
        draft: "pending".into(),
        attachments: vec!["local".into()],
        cursor: Some(("stale".into(), 42)),
    };
    assert_eq!(before, serde_json::to_vec(&book)?);
    assert!(book.select("lab", &home).is_err());
    assert!(book.session(&b, "admin").is_err());
    for (name, identity, server, user) in
        [("lab", &lab, &b, "admin"), ("work", &work, &a, "member")]
    {
        book.select(name, identity)?;
        let mut state = book.session(server, user)?;
        assert!(state.token().is_none());
        let view = state.view(id.0, id.1);
        assert!(view.draft.is_empty() && view.attachments.is_empty() && view.cursor.is_none());
        state.clear();
        state.remember(Zeroizing::new("fresh".into()), |key, _| {
            assert_eq!(key, identity);
            Ok::<(), Error>(())
        })?;
    }
    book.remove("lab", &lab)?;
    book.select("home", &home)?;
    let mut state = book.session(&a, "admin")?;
    assert_eq!(state.token(), Some("secret"));
    assert_eq!(state.view(id.0, id.1).draft, "pending");
    assert_eq!(state.view(id.0, id.1).cursor, Some(("stale".into(), 42)));
    book.remove("home", &home)?;
    assert!(book.selected().is_none());
    assert!(book.session(&a, "admin").is_err());
    Ok(())
}

#[test]
fn connection_reset_keeps_store_key() -> Result<(), Error> {
    let mut book = Connections::default();
    let server = "a".repeat(32);
    let target = Target::new("home", "http://127.0.0.1:8111", &server, "admin")?;
    let key = target.identity();
    book.add(target)?;
    book.select("home", &key)?;
    let mut state = book.session(&server, "admin")?;
    state.clear();
    state.remember(Zeroizing::new("new".into()), |actual, _| {
        assert_eq!(actual, key);
        Ok(())
    })
}

#[test]
fn connection_json_causes_are_private() {
    use std::error::Error as _;
    let Err(error) = Connections::parse(br#"{"SECRET":[]}"#) else {
        panic!("invalid directory accepted")
    };
    assert!(error.source().is_some());
    assert!(!format!("{error:?} {error}").contains("SECRET"));
}
