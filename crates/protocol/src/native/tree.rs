//! Session metadata and content-free tree for the current capability generation.
//! Positions are one-based and cannot be used as native session IDs.

use serde::{Deserialize, Serialize};

/// An explicit switch to a completed answer in this sealed history.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Navigation {
    /// One-based native entry position.
    pub position: u32,
    /// Request a model-generated summary of the abandoned branch.
    pub summarize: bool,
}

impl Navigation {
    /// Accept the exact command argument only. No implicit model calls.
    pub fn parse(argument: &str) -> Option<Self> {
        let (number, summarize) = argument
            .strip_suffix(" summary")
            .map_or((argument, false), |s| (s, true));
        let position = number.parse::<u32>().ok()?;
        (position > 0 && number == position.to_string()).then_some(Self {
            position,
            summarize,
        })
    }
}

/// A bounded window in append order. Parents can precede the window.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tree {
    /// Validated native session title, if assigned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Number of entries in the complete file, excluding the header.
    pub total: u32,
    /// Selected leaf in the native session.
    pub current: u32,
    /// Aggregate counts for the entire sealed session.
    pub stats: Stats,
    /// Last 256 entries or the entire tree if smaller.
    pub nodes: Vec<Node>,
}

/// Counts from the native session, including entries outside the window.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stats {
    /// Message entries of any kind.
    pub messages: u32,
    /// User messages.
    pub users: u32,
    /// Assistant messages, including intermediate steps.
    pub assistants: u32,
    /// Tool calls contained in assistant messages.
    pub calls: u32,
    /// Recorded tool results.
    pub results: u32,
    /// Native usage total including cache reads and writes.
    pub tokens: u64,
}

/// The only information exposed for an entry.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Zero for a root, otherwise the position of the direct parent.
    pub parent: u32,
    /// A closed classification without native labels or content.
    pub kind: Kind,
    /// Pi can prepare nonempty model input for the branch being left.
    #[serde(
        default,
        rename = "canSummarize",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub can_summarize: bool,
    /// A new private session can start just before this user message.
    #[serde(
        default,
        rename = "canFork",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub can_fork: bool,
}

/// Native entry categories used for navigation.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Model selection.
    ModelChange,
    /// Effort selection.
    ThinkingLevelChange,
    /// System message.
    System,
    /// Human input.
    User,
    /// Intermediate or unsuccessful agent output.
    Step,
    /// Completed agent response.
    Assistant,
    /// Tool response.
    #[serde(rename = "toolResult")]
    ToolResult,
    /// Context summary.
    Compaction,
    /// Summary of a previous branch.
    BranchSummary,
    /// Saved position after switching branches without a summary.
    Navigation,
    /// Native history title changed.
    SessionInfo,
    /// Other native metadata.
    Other,
}

impl Tree {
    /// Addresses are confined to the displayed generation and window.
    pub fn navigable(&self, at: u32, summarize: bool) -> bool {
        at != self.current
            && self
                .total
                .checked_sub(at)
                .and_then(|n| self.nodes.iter().rev().nth(n as usize))
                .is_some_and(|node| {
                    matches!(node.kind, Kind::Assistant) && (!summarize || node.can_summarize)
                })
    }

    /// Check window bounds and ensure all links refer to earlier positions.
    pub fn valid(&self) -> bool {
        let s = &self.stats;
        self.name
            .as_ref()
            .is_none_or(|name| super::local::Local::Rename(name.clone()).valid())
            && s.messages <= self.total
            && u64::from(s.users) + u64::from(s.assistants) + u64::from(s.results)
                <= u64::from(s.messages)
            && s.tokens < (1u64 << 53)
            && self.current > 0
            && self.current <= self.total
            && self.nodes.len() == self.total.min(256) as usize
            && self.nodes.iter().rev().enumerate().all(|(i, n)| {
                let at = self.total - i as u32;
                n.parent < at
                    && (!n.can_fork || matches!(n.kind, Kind::User))
                    && (!n.can_summarize
                        || (at != self.current && matches!(n.kind, Kind::Assistant)))
            })
    }
}

#[test]
fn tree_requires_an_existing_leaf_and_backward_edges() {
    let mut tree = Tree {
        name: None,
        stats: Stats {
            messages: 2,
            users: 1,
            assistants: 1,
            ..Default::default()
        },
        total: 2,
        current: 1,
        nodes: vec![
            Node {
                parent: 0,
                kind: Kind::User,
                can_summarize: false,
                can_fork: false,
            },
            Node {
                parent: 1,
                kind: Kind::Assistant,
                can_summarize: false,
                can_fork: false,
            },
        ],
    };
    assert!(tree.valid());
    tree.stats.results = 1;
    assert!(!tree.valid());
    tree.stats.results = 0;
    assert!(tree.navigable(2, false));
    assert!(!tree.navigable(2, true));
    tree.nodes[1].can_summarize = true;
    assert!(tree.navigable(2, true));
    tree.current = 2;
    assert!(!tree.valid());
    tree.current = 1;
    tree.nodes[1].can_summarize = false;
    assert!(!tree.navigable(1, false));
    assert!(!tree.navigable(0, false));
    assert!(!tree.navigable(4, false));
    assert!(Navigation::parse("2 summary").unwrap().summarize);
    for bad in ["0", "-1", "+1", "01", "2 extra", "2  summary", "2 summary "] {
        assert!(Navigation::parse(bad).is_none());
    }
    tree.current = 3;
    assert!(!tree.valid());
    tree.current = 2;
    tree.nodes[1].parent = 2;
    assert!(!tree.valid());
    tree.nodes.pop();
    assert!(!tree.valid());
}
