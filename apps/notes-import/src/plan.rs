//! In-memory import plan. Rendering into a node is a separate step.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::manifest::SourceKind;
use harmion_domain::AttributeValue;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LinkStats {
    pub resolved: usize,
    pub ambiguous: usize,
    pub unresolved: usize,
    pub unsupported: usize,
}

impl LinkStats {
    pub fn add(&mut self, other: Self) {
        self.resolved += other.resolved;
        self.ambiguous += other.ambiguous;
        self.unresolved += other.unresolved;
        self.unsupported += other.unsupported;
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub path: String,
    pub message: String,
}

impl Issue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlannedPage {
    /// Hex Content ID.
    pub id: String,
    /// Path or page identity for diagnostics.
    pub relative: String,
    pub title: String,
    pub body: String,
    /// Qualified attribute key (`namespace.key`) to value.
    pub attributes: BTreeMap<String, AttributeValue>,
    pub kinds: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PlannedImage {
    /// Hex Content ID.
    pub id: String,
    pub relative: String,
    pub name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub hash: [u8; 32],
}

#[derive(Debug, Default)]
pub struct SourcePlan {
    pub name: String,
    pub kind: Option<SourceKind>,
    pub pages: Vec<PlannedPage>,
    pub images: Vec<PlannedImage>,
    pub periodic: BTreeMap<String, usize>,
    pub links: LinkStats,
    pub unresolved_links: BTreeMap<String, usize>,
    pub ambiguous_links: BTreeMap<String, usize>,
    pub warnings: Vec<Issue>,
    pub failures: Vec<Issue>,
}

impl SourcePlan {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub fn merge_links(
        &mut self,
        unresolved: BTreeMap<String, usize>,
        ambiguous: BTreeMap<String, usize>,
    ) {
        for (target, count) in unresolved {
            *self.unresolved_links.entry(target).or_default() += count;
        }
        for (target, count) in ambiguous {
            *self.ambiguous_links.entry(target).or_default() += count;
        }
    }
}

#[derive(Debug, Default)]
pub struct Plan {
    pub sources: Vec<SourcePlan>,
}
