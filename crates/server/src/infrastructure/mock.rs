//! Fixed Mock frames. No command, filesystem, host or provider input.
//! The consumer also pumps the bounded producer, so dropping the stream
//! drops all work without an independent task or process to join.
pub(crate) mod native;
pub(crate) mod transfer;

use crate::application::login::follow_up::{NativeQueue, Observation, Submission};
use crate::application::{login::dispatch::MockReceiver, stream::StreamEvent};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

const CAPACITY: usize = 2;
const MAX_FRAME: usize = 256;
const FRAMES: &[&[u8]] = &[
    b"start\n",
    b"message\n",
    b"text Mock \n",
    b"text reply.\n",
    b"message-end\n",
    b"tool fixture\n",
    b"child\n",
    b"output ok\n",
    b"child-end\n",
    b"exit 0\n",
    b"end\n",
];

type Frame = &'static [u8];

struct Pump {
    source: &'static [Frame],
    tx: SyncSender<Frame>,
    rx: Receiver<Frame>,
    depth: usize,
}

impl Pump {
    fn read(&mut self) -> Option<Frame> {
        while let Some((frame, rest)) = self.source.split_first() {
            if frame.len() > MAX_FRAME {
                // Preserve the prefix already queued before reporting failure.
                break;
            }
            match self.tx.try_send(frame) {
                Ok(()) => {
                    self.depth += 1;
                    self.source = rest;
                }
                Err(TrySendError::Full(_)) => break,
                Err(TrySendError::Disconnected(_)) => return None,
            }
        }
        let frame = self.rx.try_recv().ok()?;
        self.depth -= 1;
        Some(frame)
    }
}

pub struct MockTurn {
    follow_up: Option<Correlated>,
    interactive: bool,
    changes: bool,
    answered: bool,
    decided: bool,
    pump: Option<Pump>,
    phase: Phase,
    terminal: Option<StreamEvent>,
    launch: crate::domain::profiles::Launch,
}

#[derive(Clone, Copy)]
enum Phase {
    Start,
    Message,
    FirstText,
    Text,
    Tool,
    Child,
    Output,
    ChildEnd,
    Exit,
    End,
    Done,
}

impl MockReceiver {
    pub(crate) fn take_changes_stream(&mut self) -> Option<MockTurn> {
        let mut turn = self.take_stream()?;
        turn.changes = true;
        Some(turn)
    }
    pub(crate) fn take_follow_up_stream(&mut self) -> Option<MockTurn> {
        let mut turn = self.take_stream()?;
        turn.follow_up = Some(Correlated::default());
        Some(turn)
    }
    pub(crate) fn take_interactive_stream(&mut self) -> Option<MockTurn> {
        let mut turn = self.take_stream()?;
        turn.interactive = true;
        Some(turn)
    }
    /// Take exactly one fixed stream after a fenced Mock delivery.
    pub fn take_stream(&mut self) -> Option<MockTurn> {
        std::mem::take(&mut self.pending).then(|| {
            let mut turn = MockTurn::new(FRAMES);
            turn.launch = self.launch;
            turn
        })
    }
}

impl MockTurn {
    fn new(source: &'static [Frame]) -> Self {
        let (tx, rx) = mpsc::sync_channel(CAPACITY);
        Self {
            interactive: false,
            changes: false,
            follow_up: None,
            answered: false,
            decided: false,
            pump: Some(Pump {
                source,
                tx,
                rx,
                depth: 0,
            }),
            phase: Phase::Start,
            terminal: None,
            launch: Default::default(),
        }
    }

    /// Discard prefetched data. Drain the iterator to observe cleanup and
    /// exactly one terminal event. Late cancellation cannot replace a result.
    pub fn cancel(&mut self) {
        if self.pump.take().is_some() {
            self.terminal = Some(StreamEvent::TurnInterrupted);
        }
    }

    fn cleanup(&mut self) -> Option<StreamEvent> {
        match self.phase {
            Phase::Output | Phase::ChildEnd => {
                self.phase = Phase::Exit;
                Some(StreamEvent::ChildInterrupted)
            }
            Phase::Child | Phase::Exit => {
                self.phase = Phase::Done;
                Some(StreamEvent::ToolFailed)
            }
            _ => self.terminal.take(),
        }
    }

    fn decode(&mut self) -> Option<StreamEvent> {
        use StreamEvent::*;
        let pump = self.pump.as_mut()?;
        let line = pump.read()?.strip_suffix(b"\n")?;
        let (next, event) = match (self.phase, line) {
            (Phase::Start, b"start") => (Phase::Message, TurnStarted),
            (Phase::Message, b"message") => (Phase::FirstText, MessageStarted),
            (Phase::FirstText | Phase::Text, [b't', b'e', b'x', b't', b' ', text @ ..])
                if !text.is_empty() && text.iter().all(|b| matches!(b, 32..=126)) =>
            {
                (
                    Phase::Text,
                    Text(
                        match (self.phase, self.launch.environment(), self.launch.model()) {
                            (Phase::FirstText, env, _) if self.launch.reasoning() == "high" => {
                                if env == "alternate" {
                                    "Alt deep ".into()
                                } else {
                                    "Mock deep ".into()
                                }
                            }
                            (Phase::FirstText, "alternate", _) => "Alt ".into(),
                            (Phase::Text, _, "compact") => "OK.".into(),
                            _ => std::str::from_utf8(text).ok()?.to_owned(),
                        },
                    ),
                )
            }
            (Phase::Text, b"message-end") => (Phase::Tool, MessageCompleted),
            (Phase::Tool, b"tool fixture") => (Phase::Child, ToolStarted("fixture".into())),
            (Phase::Child, b"child") => (Phase::Output, ChildSpawned),
            (Phase::Output, b"output ok") => (Phase::ChildEnd, ToolOutput("ok".into())),
            (Phase::ChildEnd, b"child-end") => (Phase::Exit, ChildCompleted),
            (Phase::Exit, b"exit 0") => (Phase::End, ToolCompleted(0)),
            (Phase::End, b"end") if pump.source.is_empty() && pump.depth == 0 => {
                self.pump = None;
                (Phase::Done, TurnCompleted)
            }
            _ => return None,
        };
        self.phase = next;
        Some(event)
    }
}

impl Iterator for MockTurn {
    type Item = StreamEvent;
    fn next(&mut self) -> Option<Self::Item> {
        let event = self.advance();
        if matches!(
            event,
            Some(
                StreamEvent::TurnCompleted | StreamEvent::TurnInterrupted | StreamEvent::TurnFailed
            )
        ) && let Some(queue) = self.follow_up.as_mut()
        {
            queue.finish();
        }
        event
    }
}

// One native item per fixture run. Interrupt drains the main stream only.
// The separate queue consumes the original input and emits its own result.
#[derive(Default)]
struct Correlated {
    item: Option<Submission>,
    observation: Option<Observation>,
}

impl NativeQueue for Correlated {
    fn supports_steer(&self) -> bool {
        true
    }

    // Consume guidance on the active stream. No queued continuation.
    fn steer(&mut self, input: Submission) -> bool {
        if self.item.is_some() || self.observation.is_some() || input.text.is_empty() {
            return false;
        }
        self.observation = Some(Observation::Applied(input.key));
        true
    }

    fn submit(&mut self, item: Submission) -> bool {
        if self.item.is_some() || self.observation.is_some() {
            return false;
        }
        self.observation = Some(Observation::Accepted(item.key.clone()));
        self.item = Some(item);
        true
    }

    fn observe(&mut self) -> Option<Observation> {
        self.observation.take()
    }
}

impl Correlated {
    fn finish(&mut self) {
        if let Some(item) = self.item.take() {
            self.observation = Some(Observation::Finished(item.key, !item.text.is_empty()));
        }
    }
}

impl MockTurn {
    fn advance(&mut self) -> Option<StreamEvent> {
        if self.pump.is_some() {
            if let Some(event) = self.decode() {
                return Some(event);
            }
            self.pump = None;
            self.terminal = Some(StreamEvent::TurnFailed);
        }
        self.cleanup()
    }
}

#[cfg(test)]
mod tests;

impl crate::application::login::playback::Output for MockTurn {
    fn recoverable(&self) -> bool {
        // The deterministic Mock has no native state outside the committed projection.
        true
    }

    fn file_evidence(&self) -> Vec<(String, crate::domain::changes::Evidence)> {
        use crate::domain::changes::Evidence::*;
        if !self.changes {
            return Vec::new();
        }
        vec![
            ("reported.txt".into(), ToolReport),
            ("outside.txt".into(), External),
            ("unknown.txt".into(), Workspace),
            ("mixed.txt".into(), ToolReport),
            ("mixed.txt".into(), External),
        ]
    }
    fn native_queue(&mut self) -> Option<&mut dyn NativeQueue> {
        self.follow_up.as_mut().map(|q| q as &mut dyn NativeQueue)
    }
    fn interactive(&self) -> bool {
        self.interactive
    }
    fn reply(&mut self, reply: crate::application::login::playback::Reply) -> bool {
        use crate::application::login::playback::Reply;
        if !self.interactive || self.pump.is_none() {
            return false;
        }
        match reply {
            Reply::Approval(allow) if !self.decided => {
                self.decided = true;
                if !allow {
                    self.cancel();
                }
            }
            Reply::Input(value) if !self.answered => {
                drop(value);
                self.answered = true;
            }
            _ => return false,
        }
        true
    }
    fn cancel(&mut self) {
        MockTurn::cancel(self)
    }
}
