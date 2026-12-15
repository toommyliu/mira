mod catalog;
mod compile;
mod file;
mod tree;

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};

pub(crate) use catalog::{Call, CheckKind, Field, Group, Input, Kind, Live, Section, Template};
pub(crate) use compile::{Problem, compile, missing};
#[cfg(test)]
pub(crate) use file::render;
pub(crate) use file::{ReadError, Saved, file_name, list, read, write};
pub(crate) use tree::{
    Anchor, Part, Place, duplicate, find, find_mut, insert, move_row, remove, rows,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct StepId(u64);

impl StepId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

pub(crate) trait Spec: Copy + PartialEq + 'static {
    fn label(self) -> &'static str;
    fn fields(self) -> &'static [Field];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    bound(
        serialize = "K: Spec + Serialize",
        deserialize = "K: Spec + Deserialize<'de>"
    ),
    from = "Stored<K>",
    into = "Stored<K>"
)]
pub(crate) struct Filled<K: Spec> {
    kind: K,
    values: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored<K> {
    kind: K,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    with: BTreeMap<String, String>,
}

impl<K: Spec> From<Stored<K>> for Filled<K> {
    fn from(mut stored: Stored<K>) -> Self {
        let values = stored
            .kind
            .fields()
            .iter()
            .map(|field| {
                stored
                    .with
                    .remove(field.key)
                    .unwrap_or_else(|| field.initial.to_owned())
            })
            .collect();
        Self {
            kind: stored.kind,
            values,
        }
    }
}

impl<K: Spec> From<Filled<K>> for Stored<K> {
    fn from(filled: Filled<K>) -> Self {
        let with = filled
            .kind
            .fields()
            .iter()
            .zip(filled.values)
            .map(|(field, value)| (field.key.to_owned(), value))
            .collect();
        Self {
            kind: filled.kind,
            with,
        }
    }
}

impl<K: Spec> Filled<K> {
    pub(crate) fn new(kind: K) -> Self {
        Self {
            kind,
            values: kind
                .fields()
                .iter()
                .map(|field| field.initial.to_owned())
                .collect(),
        }
    }

    pub(crate) fn kind(&self) -> K {
        self.kind
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = (&'static Field, &str)> {
        self.kind
            .fields()
            .iter()
            .zip(self.values.iter().map(String::as_str))
    }

    pub(crate) fn set(&mut self, index: usize, value: String) {
        if let Some(slot) = self.values.get_mut(index) {
            *slot = value;
        }
    }

    pub(crate) fn recast(&self, kind: K) -> Self {
        let mut recast = Self::new(kind);
        for (index, field) in kind.fields().iter().enumerate() {
            if let Some((_, value)) = self.values().find(|(old, _)| old.key == field.key) {
                recast.set(index, value.to_owned());
            }
        }
        recast
    }
}

pub(crate) type Action = Filled<Kind>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Check {
    #[serde(flatten)]
    pub(crate) test: Filled<CheckKind>,
    #[serde(default, rename = "not", skip_serializing_if = "is_false")]
    pub(crate) negated: bool,
}

impl Check {
    pub(crate) fn new(kind: CheckKind) -> Self {
        Self {
            test: Filled::new(kind),
            negated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Node {
    Do(Action),
    If {
        when: Check,
        then: Vec<Step>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Vec<Step>>,
    },
    While {
        when: Check,
        body: Vec<Step>,
    },
    Repeat {
        times: String,
        body: Vec<Step>,
    },
    Forever {
        body: Vec<Step>,
    },
    Wait {
        until: Check,
        timeout: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Branch {
    Main,
    Otherwise,
}

impl Node {
    pub(crate) fn list(&self, branch: Branch) -> Option<&Vec<Step>> {
        match (self, branch) {
            (Node::If { then, .. }, Branch::Main) => Some(then),
            (Node::If { otherwise, .. }, Branch::Otherwise) => otherwise.as_ref(),
            (
                Node::While { body, .. } | Node::Repeat { body, .. } | Node::Forever { body },
                Branch::Main,
            ) => Some(body),
            _ => None,
        }
    }

    pub(crate) fn list_mut(&mut self, branch: Branch) -> Option<&mut Vec<Step>> {
        match (self, branch) {
            (Node::If { then, .. }, Branch::Main) => Some(then),
            (Node::If { otherwise, .. }, Branch::Otherwise) => otherwise.as_mut(),
            (
                Node::While { body, .. } | Node::Repeat { body, .. } | Node::Forever { body },
                Branch::Main,
            ) => Some(body),
            _ => None,
        }
    }

    pub(crate) fn check(&self) -> Option<&Check> {
        match self {
            Node::If { when, .. } | Node::While { when, .. } => Some(when),
            Node::Wait { until, .. } => Some(until),
            Node::Do(_) | Node::Repeat { .. } | Node::Forever { .. } => None,
        }
    }

    pub(crate) fn check_mut(&mut self) -> Option<&mut Check> {
        match self {
            Node::If { when, .. } | Node::While { when, .. } => Some(when),
            Node::Wait { until, .. } => Some(until),
            Node::Do(_) | Node::Repeat { .. } | Node::Forever { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Step {
    #[serde(skip, default = "StepId::next")]
    pub(crate) id: StepId,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) skipped: bool,
    #[serde(flatten)]
    pub(crate) node: Node,
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        self.skipped == other.skipped && self.node == other.node
    }
}

impl Step {
    pub(crate) fn new(node: Node) -> Self {
        Self {
            id: StepId::next(),
            skipped: false,
            node,
        }
    }

    fn copy(&self) -> Self {
        let mut copy = self.clone();
        copy.renumber();
        copy
    }

    fn renumber(&mut self) {
        self.id = StepId::next();
        for branch in [Branch::Main, Branch::Otherwise] {
            if let Some(list) = self.node.list_mut(branch) {
                list.iter_mut().for_each(Step::renumber);
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Program {
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) profile: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) stop_on_failure: bool,
    #[serde(default)]
    pub(crate) steps: Vec<Step>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests;
