use std::{
    borrow::Cow,
    io::Write as _,
    ops::Range,
    sync::{Arc, Weak},
};

use serde::Serialize;

#[derive(Default)]
pub(super) struct Snapshot {
    body: Vec<u8>,
    head: Range<usize>,
    lists: Vec<List>,
    last: Weak<Self>,
    changes: Option<Vec<u8>>,
}

struct List {
    name: &'static str,
    rows: Vec<Range<usize>>,
}

impl Snapshot {
    pub(super) fn of(head: &impl Serialize) -> Self {
        let body = serde_json::to_vec(head).expect("snapshots serialize");
        Self {
            head: 0..body.len() - 1,
            body,
            ..Self::default()
        }
    }

    pub(super) fn after(mut self, last: &Arc<Self>) -> Self {
        self.changes = self.diff(last);
        self.last = Arc::downgrade(last);
        self
    }

    pub(super) fn list(mut self, name: &'static str, rows: &[impl Serialize]) -> Self {
        self.body.pop();
        open(&mut self.body, name);
        let rows = rows
            .iter()
            .enumerate()
            .map(|(at, row)| {
                if at > 0 {
                    self.body.push(b',');
                }
                let start = self.body.len();
                serde_json::to_writer(&mut self.body, row).expect("snapshots serialize");
                start..self.body.len()
            })
            .collect();
        self.body.extend_from_slice(b"]}");
        self.lists.push(List { name, rows });
        self
    }

    pub(super) fn body(&self) -> &[u8] {
        &self.body
    }

    pub(super) fn changes_since(&self, sent: &Arc<Self>) -> Option<Cow<'_, [u8]>> {
        if self.last.as_ptr() == Arc::as_ptr(sent) {
            self.changes.as_deref().map(Cow::Borrowed)
        } else {
            self.diff(sent).map(Cow::Owned)
        }
    }

    fn diff(&self, sent: &Self) -> Option<Vec<u8>> {
        if self.lists.len() != sent.lists.len() {
            return None;
        }
        let mut changes = self.body[self.head.clone()].to_vec();
        for (list, before) in self.lists.iter().zip(&sent.lists) {
            if list.rows.len() != before.rows.len() {
                return None;
            }
            open(&mut changes, list.name);
            let mut separator = "";
            for (at, (row, was)) in list.rows.iter().zip(&before.rows).enumerate() {
                let row = &self.body[row.clone()];
                if row != &sent.body[was.clone()] {
                    write!(changes, "{separator}[{at},").expect("writing to memory works");
                    changes.extend_from_slice(row);
                    changes.push(b']');
                    separator = ",";
                }
            }
            changes.push(b']');
        }
        changes.push(b'}');
        Some(changes)
    }
}

fn open(body: &mut Vec<u8>, list: &str) {
    write!(body, r#","{list}":["#).expect("writing to memory works");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn snapshot(revision: u64, accounts: &[Value], setups: &[Value]) -> Arc<Snapshot> {
        let snapshot = Snapshot::of(&json!({"revision": revision}))
            .list("accounts", accounts)
            .list("setups", setups);
        Arc::new(snapshot)
    }

    #[test]
    fn changes_hold_the_head_and_only_the_rows_that_differ_at_their_place() {
        let first = snapshot(1, &[json!("a"), json!("b"), json!("c")], &[json!("x")]);
        assert_eq!(
            str::from_utf8(first.body()).unwrap(),
            r#"{"revision":1,"accounts":["a","b","c"],"setups":["x"]}"#
        );
        for (accounts, setups, expected) in [
            (["a", "b", "c"], "x", json!({"accounts": [], "setups": []})),
            (
                ["A", "b", "C"],
                "x",
                json!({"accounts": [[0, "A"], [2, "C"]], "setups": []}),
            ),
            (
                ["b", "a", "c"],
                "y",
                json!({"accounts": [[0, "b"], [1, "a"]], "setups": [[0, "y"]]}),
            ),
        ] {
            let mut expected = expected;
            expected["revision"] = json!(2);
            let next = snapshot(2, &accounts.map(Value::from), &[setups.into()]);
            let changes = next.changes_since(&first).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&changes).unwrap(), expected);
        }
    }

    #[test]
    fn a_viewer_that_missed_an_update_gets_everything_since_the_last_one_it_saw() {
        let publish = |revision: u64, accounts: [&str; 2], last: &Arc<Snapshot>| {
            Arc::new(
                Snapshot::of(&json!({"revision": revision}))
                    .list("accounts", &accounts)
                    .after(last),
            )
        };
        let first = publish(1, ["a", "b"], &Arc::default());
        let second = publish(2, ["A", "b"], &first);
        let third = publish(3, ["A", "B"], &second);
        let accounts = |sent| {
            let changes = third.changes_since(sent).unwrap();
            serde_json::from_slice::<Value>(&changes).unwrap()["accounts"].clone()
        };
        assert_eq!(accounts(&second), json!([[1, "B"]]));
        assert_eq!(accounts(&first), json!([[0, "A"], [1, "B"]]));
        assert!(first.changes_since(&Arc::default()).is_none());
    }

    #[test]
    fn a_list_that_grew_or_shrank_has_no_changes_to_send() {
        let first = snapshot(1, &[json!("a")], &[]);
        for next in [
            snapshot(2, &[], &[]),
            snapshot(2, &[json!("a"), json!("b")], &[]),
            snapshot(2, &[json!("a")], &[json!("x")]),
        ] {
            assert!(next.changes_since(&first).is_none());
        }
    }
}
