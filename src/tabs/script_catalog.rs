use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui::{App, Global, SharedString};

use crate::scripting::catalog::{file_name, read_name};

#[derive(Default)]
struct CachedName {
    revision: u64,
    name: Option<SharedString>,
}

#[derive(Default)]
pub(crate) struct ScriptCatalog {
    revision: Cell<u64>,
    names: RefCell<HashMap<PathBuf, CachedName>>,
}

impl Global for ScriptCatalog {}

impl ScriptCatalog {
    fn next_revision(&self) -> u64 {
        let next = self.revision.get() + 1;
        self.revision.set(next);
        next
    }
}

pub(crate) fn begin_scan(cx: &App) -> u64 {
    cx.try_global::<ScriptCatalog>()
        .map_or(0, ScriptCatalog::next_revision)
}

pub(crate) fn name(path: &Path, cx: &App) -> SharedString {
    if let Some(catalog) = cx.try_global::<ScriptCatalog>() {
        if let Some(cached) = catalog.names.borrow().get(path) {
            return cached
                .name
                .clone()
                .unwrap_or_else(|| file_name(path).into());
        }
        refresh(path, cx);
    }
    file_name(path).into()
}

pub(crate) fn refresh(path: &Path, cx: &App) {
    let entry = path.to_owned();
    let read_path = entry.clone();
    resolve(entry, async move { read_name(&read_path).into() }, cx);
}

pub(crate) fn learn_at(
    revision: u64,
    names: impl IntoIterator<Item = (PathBuf, SharedString)>,
    cx: &mut App,
) {
    let Some(catalog) = cx.try_global::<ScriptCatalog>() else {
        return;
    };
    let mut known = catalog.names.borrow_mut();
    let mut changed = false;
    for (path, name) in names {
        let cached = known.entry(path).or_default();
        if cached.revision > revision {
            continue;
        }
        cached.revision = revision;
        if cached.name.as_ref() != Some(&name) {
            cached.name = Some(name);
            changed = true;
        }
    }
    drop(known);
    if changed {
        cx.global_mut::<ScriptCatalog>();
    }
}

#[cfg(test)]
pub(crate) fn learn(names: impl IntoIterator<Item = (PathBuf, SharedString)>, cx: &mut App) {
    let revision = begin_scan(cx);
    learn_at(revision, names, cx);
}

fn resolve(path: PathBuf, read: impl Future<Output = SharedString> + Send + 'static, cx: &App) {
    let Some(catalog) = cx.try_global::<ScriptCatalog>() else {
        return;
    };
    let revision = catalog.next_revision();
    catalog.names.borrow_mut().entry(path.clone()).or_default();
    let read = cx.background_executor().spawn(read);
    cx.spawn(async move |cx| {
        let name = read.await;
        cx.update(|cx| learn_at(revision, [(path, name)], cx));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, fs, rc::Rc};

    use super::*;

    #[gpui::test]
    fn a_scan_supersedes_pending_reads_even_when_the_name_is_unchanged(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hunt.ts");
        fs::write(&path, "export const meta = { name: 'Old' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let changes = Rc::new(Cell::new(0));
        let _watch = cx.update(|cx| {
            let changes = changes.clone();
            cx.observe_global::<ScriptCatalog>(move |_| changes.set(changes.get() + 1))
        });
        let scan = |cx: &mut App| learn([(path.clone(), "New".into())], cx);
        cx.update(|cx| {
            assert_eq!(name(&path, cx), "hunt.ts");
            scan(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        assert_eq!(changes.get(), 1);

        cx.update(|cx| {
            refresh(&path, cx);
            scan(cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        assert_eq!(changes.get(), 1);
    }

    #[gpui::test]
    fn a_stale_scan_cannot_overwrite_or_invalidate_a_newer_refresh(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let hunt = dir.path().join("hunt.ts");
        let other = dir.path().join("other.ts");
        fs::write(&hunt, "export const meta = { name: 'New' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let changes = Rc::new(Cell::new(0));
        let _watch = cx.update(|cx| {
            let changes = changes.clone();
            cx.observe_global::<ScriptCatalog>(move |_| changes.set(changes.get() + 1))
        });

        let scan_rev = cx.update(|cx| {
            let rev = begin_scan(cx);
            refresh(&hunt, cx);
            rev
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        let after_refresh = changes.get();

        cx.update(|cx| learn_at(scan_rev, [(hunt.clone(), "Old".into())], cx));
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        assert_eq!(changes.get(), after_refresh);

        cx.update(|cx| {
            learn_at(
                scan_rev,
                [
                    (hunt.clone(), "Old".into()),
                    (other.clone(), "Other".into()),
                ],
                cx,
            )
        });
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "New");
        assert_eq!(cx.update(|cx| name(&other, cx)), "Other");
        assert_eq!(changes.get(), after_refresh + 1);

        let (finish_refresh, wait_refresh) = futures::channel::oneshot::channel();
        let second_scan = cx.update(|cx| {
            let rev = begin_scan(cx);
            resolve(
                hunt.clone(),
                async move {
                    wait_refresh.await.unwrap();
                    "Newest".into()
                },
                cx,
            );
            rev
        });
        cx.update(|cx| learn_at(second_scan, [(hunt.clone(), "FromScan".into())], cx));
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "FromScan");
        finish_refresh.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&hunt, cx)), "Newest");
    }

    #[gpui::test]
    fn a_late_refresh_cannot_replace_a_newer_refresh(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hunt.ts");
        fs::write(&path, "export const meta = { name: 'New' };").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let (finish, wait) = futures::channel::oneshot::channel();
        cx.update(|cx| {
            resolve(
                path.clone(),
                async move {
                    wait.await.unwrap();
                    "Old".into()
                },
                cx,
            );
            refresh(&path, cx);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
        let _watch = cx.update(|cx| {
            cx.observe_global::<ScriptCatalog>(|_| panic!("stale read notified observers"))
        });
        finish.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| name(&path, cx)), "New");
    }

    #[gpui::test]
    fn names_come_from_meta_once_read(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path();
        let hunt = temp.join("hunt.ts");
        let plain = temp.join("plain.ts");
        fs::write(&hunt, "export const meta = { name: \"Hunt\" };").unwrap();
        fs::write(&plain, "export default function* () {}").unwrap();
        cx.update(|cx| cx.set_global(ScriptCatalog::default()));
        let changes = Rc::new(Cell::new(0));
        let _watch = cx.update(|cx| {
            let changes = changes.clone();
            cx.observe_global::<ScriptCatalog>(move |_| changes.set(changes.get() + 1))
        });
        let name = |path: &Path, cx: &mut gpui::TestAppContext| cx.update(|cx| name(path, cx));

        assert_eq!(name(&hunt, cx), "hunt.ts");
        cx.run_until_parked();
        assert_eq!(name(&hunt, cx), "Hunt");
        assert_eq!(name(&plain, cx), "plain.ts");
        cx.run_until_parked();
        assert_eq!(name(&plain, cx), "plain.ts");
        assert_eq!(name(&temp.join("missing.ts"), cx), "missing.ts");
        let seen = changes.get();
        assert!(seen > 0, "observers hear about resolved names");

        fs::write(&hunt, "export const meta = { name: \"Hunt Ultra\" };").unwrap();
        cx.update(|cx| refresh(&hunt, cx));
        assert_eq!(
            name(&hunt, cx),
            "Hunt",
            "the old name stays until the new one is read"
        );
        cx.run_until_parked();
        assert_eq!(name(&hunt, cx), "Hunt Ultra");

        let seen = changes.get();
        cx.update(|cx| learn([(hunt.clone(), "Hunt Ultra".into())], cx));
        assert_eq!(changes.get(), seen, "learning a known name changes nothing");
        cx.update(|cx| learn([(plain.clone(), "Plain".into())], cx));
        assert_eq!(name(&plain, cx), "Plain");
    }
}
