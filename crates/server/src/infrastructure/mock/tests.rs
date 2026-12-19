use super::{CAPACITY, FRAMES, MockTurn, StreamEvent::*};

#[test]
fn mock_stream_cancel_at_every_boundary() {
    for n in 0..=FRAMES.len() {
        let mut turn = MockTurn::new(FRAMES);
        let prefix: Vec<_> = turn.by_ref().take(n).collect();
        assert_eq!(prefix.len(), n);
        if let Some(pump) = &turn.pump {
            assert!(pump.depth < CAPACITY);
        }
        turn.cancel();
        turn.cancel();
        assert!(turn.pump.is_none());
        let tail: Vec<_> = turn.by_ref().collect();
        let expected = match n {
            6 | 9 => vec![ToolFailed, TurnInterrupted],
            7 | 8 => vec![ChildInterrupted, ToolFailed, TurnInterrupted],
            11 => vec![],
            _ => vec![TurnInterrupted],
        };
        assert_eq!(tail, expected);
        assert_eq!(turn.next(), None);
    }
}

#[test]
fn mock_stream_truncation_fails_without_inventing_output() {
    for n in 0..FRAMES.len() {
        let mut turn = MockTurn::new(&FRAMES[..n]);
        assert_eq!(
            turn.by_ref().take(n).collect::<Vec<_>>(),
            MockTurn::new(FRAMES).take(n).collect::<Vec<_>>()
        );
        let first = turn.next().unwrap();
        turn.cancel();
        let tail: Vec<_> = std::iter::once(first).chain(turn).collect();
        assert_eq!(tail.last(), Some(&TurnFailed));
        assert_eq!(tail.contains(&ChildInterrupted), matches!(n, 7 | 8));
        assert!(
            tail.iter()
                .all(|event| matches!(event, ChildInterrupted | ToolFailed | TurnFailed))
        );
    }
    const BAD: &[&[super::Frame]] = &[
        &[b"start\n", b"message\n", b"text partial"],
        &[b"start\n", b"message\n", b"text bad\nframe\n"],
        &[b"start\n", b"message\n", &[b'x'; 257]],
        &[b"start\n", b"message\n", b"end\n"],
    ];
    for frames in BAD {
        assert_eq!(
            MockTurn::new(frames).collect::<Vec<_>>(),
            vec![TurnStarted, MessageStarted, TurnFailed]
        );
    }
}
