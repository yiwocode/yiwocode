//! Ordered adapter observations. The coordinator supplies turn and item
//! identity and persists each observation before publishing it.
#[cfg_attr(test, derive(Debug))]
#[derive(PartialEq, Eq)]
pub enum StreamEvent {
    TurnStarted,
    MessageStarted,
    Text(String),
    MessageCompleted,
    ToolStarted(String),
    ToolOutput(String),
    ToolCompleted(i32),
    ToolFailed,
    ChildSpawned,
    ChildCompleted,
    ChildInterrupted,
    TurnCompleted,
    TurnInterrupted,
    TurnFailed,
}
