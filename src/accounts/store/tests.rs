use std::{cell::Cell, fs, rc::Rc};

use super::READS;
use crate::{
    accounts::{AccountsStore, Draft, SetupsStore, install_from, reload, setups::Setups, sync},
    data_file,
};

fn draft(username: &str) -> Draft {
    Draft {
        username: username.into(),
        password: "saved".into(),
        ..Draft::default()
    }
}

#[test]
fn opening_a_store_reads_its_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let before = READS.get();
    let store = SetupsStore::open(dir.path().join("setups.json"));
    assert!(store.setups().is_empty() && store.open_error().is_none());
    assert_eq!(READS.get() - before, 1);
}

#[gpui::test]
fn unreadable_files_are_protected_until_reload(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    cx.update(|cx| install_from(dir.path(), cx));
    fs::write(&path, "{").unwrap();
    cx.update(|cx| SetupsStore::create_setup(vec![], vec![], cx).unwrap());
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(SetupsStore::read(cx).open_error().is_some());
        assert!(SetupsStore::read(cx).save_error().is_some());
        assert!(SetupsStore::create_setup(vec![], vec![], cx).is_err());
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    Setups::default().save(&path);
    cx.update(reload);
    cx.read(|cx| assert!(SetupsStore::read(cx).open_error().is_none()));
    cx.update(|cx| SetupsStore::create_setup(vec![], vec![], cx).unwrap());
    cx.run_until_parked();
    assert_eq!(Setups::open(&path).unwrap().list().len(), 1);
}

#[gpui::test]
fn observers_see_the_persisted_account_after_a_save(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| install_from(dir.path(), cx));
    let seen = Rc::new(Cell::new(0));
    let observed = seen.clone();
    let _watch = cx.update(|cx| {
        cx.observe_global::<AccountsStore>(move |cx| {
            observed.set(AccountsStore::read(cx).accounts().len());
        })
    });
    cx.update(|cx| AccountsStore::save_account(None, draft("main"), cx))
        .unwrap();
    assert_eq!(seen.get(), 1);
    cx.run_until_parked();
    let saved = crate::accounts::Accounts::open(dir.path().join("accounts.json")).unwrap();
    cx.read(|cx| assert_eq!(AccountsStore::read(cx).accounts(), saved.list()));
}

#[gpui::test]
fn quit_drains_pending_edits_in_order(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        let id = SetupsStore::create_setup(vec![], vec![], cx).unwrap();
        SetupsStore::rename_setup(id, "Daily", cx).unwrap();
        assert_eq!(SetupsStore::read(cx).setup(id).unwrap().name, "Daily");
        id
    });
    cx.quit();
    let saved = Setups::open(dir.path().join("setups.json")).unwrap();
    assert_eq!(saved.get(id).unwrap().name, "Daily");
}

#[gpui::test]
fn an_external_change_refreshes_the_setups_for_the_next_edit(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        SetupsStore::create_setup(vec![], vec![], cx).unwrap()
    });
    cx.run_until_parked();
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    cx.update(|cx| SetupsStore::rename_setup(id, "Stale", cx).unwrap());
    cx.run_until_parked();
    cx.update(|cx| {
        let store = SetupsStore::read(cx);
        assert_eq!(
            store.save_error().unwrap(),
            "couldn't save the setups: setups.json changed outside Mira"
        );
        assert_eq!(store.setup(id).unwrap().name, "External");
        SetupsStore::create_setup(vec![], vec![], cx).unwrap();
    });
    cx.run_until_parked();
    let reopened = Setups::open(&path).unwrap();
    assert_eq!(reopened.get(id).unwrap().name, "External");
    assert_eq!(reopened.list().len(), 2);
    assert!(cx.read(|cx| SetupsStore::read(cx).save_error().is_none()));
}

#[gpui::test]
fn a_failed_write_rolls_back_dependent_edits_and_allows_retry(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        SetupsStore::create_setup(vec![], vec![], cx).unwrap()
    });
    cx.run_until_parked();
    let original = fs::read(&path).unwrap();
    let failures = Rc::new(Cell::new(0));
    let blocked = data_file::block_replacement(&path);
    cx.update(|cx| {
        for _ in 0..2 {
            let failures = failures.clone();
            SetupsStore::duplicate_setup(id, cx).unwrap();
            SetupsStore::after_save(cx, |_| panic!("the save failed"));
            SetupsStore::on_failure(cx, move |_, _| failures.set(failures.get() + 1));
        }
        assert_eq!(SetupsStore::read(cx).setups().len(), 3);
    });
    cx.run_until_parked();
    assert_eq!(failures.get(), 2);
    assert_eq!(fs::read(&path).unwrap(), original);
    drop(blocked);
    cx.update(|cx| {
        let store = SetupsStore::read(cx);
        assert!(store.save_error().is_some());
        assert_eq!(store.setups(), Setups::open(&path).unwrap().list());
        SetupsStore::rename_setup(id, "Retry", cx).unwrap();
    });
    cx.run_until_parked();
    let reopened = Setups::open(&path).unwrap();
    assert_eq!(reopened.list().len(), 1);
    assert_eq!(reopened.get(id).unwrap().name, "Retry");
    assert!(cx.read(|cx| SetupsStore::read(cx).save_error().is_none()));
}

#[gpui::test]
async fn a_sync_picks_up_an_external_change_and_leaves_unchanged_files_unread(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        SetupsStore::create_setup(vec![], vec![], cx).unwrap()
    });
    sync(&mut cx.to_async()).await.unwrap();
    let before = (
        READS.get(),
        cx.read(|cx| SetupsStore::read(cx).generation()),
    );
    sync(&mut cx.to_async()).await.unwrap();
    let after = (
        READS.get(),
        cx.read(|cx| SetupsStore::read(cx).generation()),
    );
    assert_eq!(after, before);

    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| {
        let store = SetupsStore::read(cx);
        assert_eq!(store.setup(id).unwrap().name, "External");
        assert_ne!(store.generation(), before.1);
    });
}
