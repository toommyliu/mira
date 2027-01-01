use std::{
    borrow::Cow,
    io::Write as _,
    ops::Range,
    sync::{Arc, Weak},
};

use serde::Serialize;

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) revision: u64,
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
    pub(super) fn of(revision: u64, head: &impl Serialize) -> Self {
        let body = serde_json::to_vec(head).expect("snapshots serialize");
        Self {
            revision,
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
                self.splice(&mut changes, list, sent, before);
                continue;
            }
            open(&mut changes, list.name);
            let mut separator = "";
            for (at, (row, was)) in list.rows.iter().zip(&before.rows).enumerate() {
                let row = &self.body[row.clone()];
                let old = &sent.body[was.clone()];
                if row != old {
                    write!(changes, "{separator}[{at},").expect("writing to memory works");
                    let update = match list.name {
                        "accounts" | "tabs" => changed_field(row, old).unwrap_or(row),
                        _ => row,
                    };
                    changes.extend_from_slice(update);
                    changes.push(b']');
                    separator = ",";
                }
            }
            changes.push(b']');
        }
        changes.push(b'}');
        Some(changes)
    }

    fn splice(&self, changes: &mut Vec<u8>, list: &List, sent: &Self, before: &List) {
        let same = |a: usize, b: usize| {
            self.body[list.rows[a].clone()] == sent.body[before.rows[b].clone()]
        };
        let (mut end, mut to) = (list.rows.len(), before.rows.len());
        let mut from = 0;
        while from < end.min(to) && same(from, from) {
            from += 1;
        }
        while end > from && to > from && same(end - 1, to - 1) {
            end -= 1;
            to -= 1;
        }
        write!(
            changes,
            r#","{}":{{"from":{from},"to":{to},"rows":["#,
            list.name
        )
        .expect("writing to memory works");
        if from < end {
            changes.extend_from_slice(&self.body[list.rows[from].start..list.rows[end - 1].end]);
        }
        changes.extend_from_slice(b"]}");
    }
}

fn changed_field<'a>(row: &'a [u8], old: &[u8]) -> Option<&'a [u8]> {
    fn split(rest: &str) -> Option<(&str, &str)> {
        let mut values =
            serde_json::Deserializer::from_str(rest).into_iter::<serde::de::IgnoredAny>();
        values.next()?.ok()?;
        Some(rest.split_at(values.byte_offset()))
    }
    let row = str::from_utf8(row).ok()?;
    let old = str::from_utf8(old).ok()?;
    // These keys occur once per row. Quotes inside strings are escaped.
    let changed = |key: &str| {
        let (_, rest) = row.split_once(key)?;
        let previous = old.strip_prefix(&row[..row.len() - rest.len()])?;
        let (value, suffix) = split(rest)?;
        let (_, end) = split(previous)?;
        (suffix == end).then_some(value.as_bytes())
    };
    // A bare null clears script activity. Clearing a place needs the full row.
    changed(r#""activity":"#).or_else(|| changed(r#""place":"#).filter(|v| *v != b"null"))
}

fn open(body: &mut Vec<u8>, list: &str) {
    write!(body, r#","{list}":["#).expect("writing to memory works");
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn snapshot(revision: u64, accounts: &[Value], setups: &[Value]) -> Arc<Snapshot> {
        let snapshot = Snapshot::of(revision, &json!({"revision": revision}))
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
    fn activity_alone_can_replace_the_text_or_clear_it() {
        let row = |activity: Option<&str>, revision: u64| json!({"script":{"activity": activity}, "revision":revision});
        let text = "Found \"activity\":\n水";
        let first = snapshot(1, &[row(None, 1), row(Some(text), 1), row(None, 1)], &[]);
        let changed = row(Some(text), 2);
        let next = snapshot(2, &[row(Some(text), 1), row(None, 1), changed.clone()], &[]);
        let changes = next.changes_since(&first).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&changes).unwrap()["accounts"],
            json!([[0, text], [1, null], [2, changed]])
        );
    }

    #[test]
    fn a_place_update_sends_the_location_unless_it_clears_or_other_fields_change() {
        let place = json!({"server":"Artix","area":"forest","cell":"r2"});
        let moved = json!({"place":place, "script":{"activity":"Hunt"}});
        let cleared = json!({"place":null, "script":{"activity":"Hunt"}});
        let both = json!({"place":place, "script":{"activity":"Wait"}});
        let first = snapshot(1, &[cleared.clone(), moved.clone(), cleared.clone()], &[]);
        let next = snapshot(2, &[moved, cleared.clone(), both.clone()], &[]);
        let changes = next.changes_since(&first).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&changes).unwrap()["accounts"],
            json!([[0, place], [1, cleared], [2, both]])
        );
    }

    #[test]
    fn a_viewer_that_missed_an_update_gets_everything_since_the_last_one_it_saw() {
        let publish = |revision: u64, accounts: [&str; 2], last: &Arc<Snapshot>| {
            Arc::new(
                Snapshot::of(revision, &json!({"revision": revision}))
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
    fn a_resize_keeps_both_ends_and_sends_only_the_replacement() {
        let first = snapshot(1, &[json!("a"), json!("b"), json!("c")], &[json!("x")]);
        let next = snapshot(2, &[json!("a"), json!("c")], &[json!("x"), json!("y")]);
        let changes = next.changes_since(&first).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&changes).unwrap(),
            json!({
                "revision": 2,
                "accounts": {"from": 1, "to": 2, "rows": []},
                "setups": {"from": 1, "to": 1, "rows": ["y"]},
            })
        );
    }
}
