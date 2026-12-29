//! A volatile, per-command projection. No answer, usage or history fields.
use super::eligible;
use zeroize::Zeroizing;

const LIMIT: usize = 65536;
const MAX_BLOCKS: usize = 128;

/// The cursor before the block and the length of the preceding UTF-8 text.
/// No second copy of visible content is retained.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Boundary {
    pub after: i64,
    pub offset: usize,
}

pub(crate) enum Signal {
    Start,
    Delta(String),
    End,
    Transition,
}

#[derive(Default)]
pub(crate) struct Thinking {
    blocks: Vec<Boundary>,
    depth: Option<u32>,
    inferred: bool,
    text: Zeroizing<String>,
    separate: bool,
    limited: bool,
    revision: u64,
}

pub(crate) struct Reading {
    pub blocks: Vec<Boundary>,
    pub turn: String,
    pub revision: u64,
    pub ended: bool,
    pub active: bool,
    pub inferred: bool,
    pub text: String,
    pub limited: bool,
}

impl Thinking {
    pub fn opens_block(&self, signal: &Signal) -> bool {
        if self.limited || self.blocks.len() >= MAX_BLOCKS || self.text.len() == LIMIT {
            return false;
        }
        match signal {
            Signal::Start => self.depth.unwrap_or_default() == 0,
            Signal::Delta(part) => {
                !part.is_empty()
                    && (self.blocks.is_empty()
                        || (self.separate && self.depth.unwrap_or_default() == 0))
                    && self
                        .blocks
                        .last()
                        .is_none_or(|b| b.offset < self.text.len())
            }
            _ => false,
        }
    }

    pub fn mark_block(&mut self, after: i64) {
        // Adjacent activity-only signals have no intervening visible text.
        if let Some(last) = self
            .blocks
            .last_mut()
            .filter(|b| b.offset == self.text.len())
        {
            last.after = after;
        } else if self.blocks.len() < MAX_BLOCKS {
            self.blocks.push(Boundary {
                after,
                offset: self.text.len(),
            });
        }
    }

    pub fn apply(&mut self, signal: Signal) {
        match signal {
            Signal::Transition => return self.transition(),
            Signal::Start => {
                self.depth = Some(self.depth.unwrap_or_default().saturating_add(1));
                self.inferred = false;
                self.separate = true;
            }
            Signal::End => {
                self.depth = Some(self.depth.unwrap_or_default().saturating_sub(1));
                self.inferred = false;
                self.separate = true;
            }
            Signal::Delta(part) => {
                if part.is_empty() {
                    return;
                }
                self.inferred = self.depth.is_none();
                if !self.limited {
                    if self.separate && !self.text.is_empty() && self.text.len() < LIMIT {
                        self.text.push('\n');
                    }
                    self.separate = false;
                    let end = part.floor_char_boundary((LIMIT - self.text.len()).min(part.len()));
                    self.text.push_str(&part[..end]);
                    self.limited = end < part.len();
                }
            }
        }
        self.revision += 1;
    }

    pub fn transition(&mut self) {
        if self.inferred {
            self.inferred = false;
            self.separate = true;
            self.revision += 1;
        }
    }

    pub fn read(&self, turn: &str, running: bool) -> Option<Reading> {
        if self.revision == 0 {
            return None;
        }
        let visible = eligible(&self.text);
        Some(Reading {
            blocks: if visible {
                self.blocks.clone()
            } else {
                Vec::new()
            },
            turn: turn.into(),
            revision: self.revision,
            ended: self.depth == Some(0),
            active: running && (self.depth.unwrap_or_default() > 0 || self.inferred),
            inferred: running && self.inferred,
            text: if visible {
                self.text.to_string()
            } else {
                String::new()
            },
            limited: self.limited || (!visible && !self.text.trim().is_empty()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_track_utf8_across_native_and_inferred_phases() {
        let mut t = Thinking::default();
        for (seq, signal) in [
            (2, Signal::Start),
            (2, Signal::Delta("先".into())),
            (2, Signal::End),
            (9, Signal::Start),
            (9, Signal::Delta("next\nline".into())),
            (9, Signal::End),
        ] {
            if t.opens_block(&signal) {
                t.mark_block(seq);
            }
            t.apply(signal);
        }
        let v = t.read("t", false).unwrap();
        assert_eq!(v.text, "先\nnext\nline");
        assert_eq!(
            v.blocks,
            [
                Boundary {
                    after: 2,
                    offset: 0
                },
                Boundary {
                    after: 9,
                    offset: 3
                }
            ]
        );
        t.apply(Signal::Delta("\u{202e}".into()));
        let v = t.read("t", false).unwrap();
        assert!(v.text.is_empty() && v.blocks.is_empty());
        let mut t = Thinking::default();
        for seq in 0..200 {
            let part = Signal::Delta("a".into());
            if t.opens_block(&part) {
                t.mark_block(seq);
            }
            t.apply(part);
            t.transition();
        }
        assert_eq!(t.blocks.len(), MAX_BLOCKS);
        assert_eq!(t.blocks[1].offset, 1);
    }

    #[test]
    fn boundaries_and_content_are_independent() {
        let mut t = Thinking::default();
        assert!(t.read("t", true).is_none());
        t.apply(Signal::Start);
        let v = t.read("t", true).unwrap();
        assert!(v.active && !v.inferred && v.text.is_empty());
        t.apply(Signal::Delta("first".into()));
        t.transition();
        assert!(t.read("t", true).unwrap().active);
        t.apply(Signal::End);
        let v = t.read("t", true).unwrap();
        assert!(!v.active && v.text == "first");
        t.apply(Signal::Start);
        t.apply(Signal::Delta("second".into()));
        let v = t.read("t", false).unwrap();
        assert!(!v.active && v.text == "first\nsecond");
    }

    #[test]
    fn deltas_only_stop_at_transition_and_never_become_native() {
        let mut t = Thinking::default();
        t.apply(Signal::Delta("a".into()));
        let v = t.read("t", true).unwrap();
        assert!(v.active && v.inferred);
        t.transition();
        assert!(!t.read("t", true).unwrap().active);
        t.apply(Signal::Delta("b".into()));
        assert_eq!(t.read("t", true).unwrap().text, "a\nb");
        assert!(!t.read("t", false).unwrap().active);
    }

    #[test]
    fn filter_across_chunks_and_bound_utf8_without_affecting_answers() {
        let mut t = Thinking::default();
        for s in ["pass", "word=x"] {
            t.apply(Signal::Delta(s.into()));
        }
        let v = t.read("t", true).unwrap();
        assert!(v.limited && v.text.is_empty());
        let mut t = Thinking::default();
        t.apply(Signal::Delta("界".repeat(LIMIT)));
        let v = t.read("t", true).unwrap();
        assert!(v.limited && v.text.len() == LIMIT - 1);
    }
}
