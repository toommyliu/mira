use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc};

use super::READS;
use crate::{
    accounts::{
        AccountId, AccountsStore, Draft, SaveError, SetupsStore, account_settings, install_from,
        reload, setups::Setups, sync,
    },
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

#[gpui::test]
fn every_action_added_to_one_edit_runs(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    let ran = Rc::new(Cell::new((0, 0)));
    let edit = |cx: &mut gpui::App| {
        SetupsStore::create_setup(vec![], vec![], cx).unwrap();
        for _ in 0..2 {
            let (saved, failed) = (ran.clone(), ran.clone());
            SetupsStore::after_save(cx, move |_| saved.set((saved.get().0 + 1, saved.get().1)));
            SetupsStore::on_failure(cx, move |_, _| {
                failed.set((failed.get().0, failed.get().1 + 1));
            });
        }
    };
    cx.update(|cx| {
        install_from(dir.path(), cx);
        edit(cx);
    });
    cx.run_until_parked();
    assert_eq!(ran.get(), (2, 0));
    let blocked = data_file::block_replacement(&path);
    cx.update(edit);
    cx.run_until_parked();
    drop(blocked);
    assert_eq!(ran.get(), (2, 2));
}

fn setup_of(usernames: &[&str], folder: &std::path::Path, cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        install_from(folder, cx);
        account_settings::init(folder.join("characters"), cx);
        let members = usernames
            .iter()
            .map(|name| AccountsStore::save_account(None, draft(name), cx).unwrap())
            .collect();
        SetupsStore::create_setup(members, vec![], cx).unwrap();
    });
    cx.run_until_parked();
}

fn members(folder: &std::path::Path) -> Vec<(String, Vec<String>)> {
    Setups::open(folder.join("setups.json"))
        .unwrap()
        .list()
        .iter()
        .map(|setup| {
            let members = setup.members.iter().map(|id| id.as_str().to_owned());
            (setup.name.clone(), members.collect())
        })
        .collect()
}

#[gpui::test]
fn a_rename_and_a_removal_reach_setups_that_changed_outside_mira(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main", "alt", "third"], dir.path(), cx);
    cx.update(|cx| {
        AccountsStore::save_account(Some(&AccountId::of("main")), draft("prime"), cx).unwrap();
        AccountsStore::save_account(Some(&AccountId::of("prime")), draft("first"), cx).unwrap();
        AccountsStore::remove_account(&AccountId::of("alt"), cx).unwrap();
    });
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    cx.run_until_parked();
    let expected = [(
        "External".to_owned(),
        vec!["first".to_owned(), "third".to_owned()],
    )];
    assert_eq!(members(dir.path()), expected);
    cx.read(|cx| {
        let store = SetupsStore::read(cx);
        assert_eq!(store.save_error(), None);
        assert!(!store.setups()[0].has(&AccountId::of("main")));
    });
}

#[gpui::test]
fn a_removal_reaches_a_setup_that_took_the_account_in_outside_mira(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main"], dir.path(), cx);
    cx.update(|cx| AccountsStore::save_account(None, draft("alt"), cx).unwrap());
    cx.run_until_parked();
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("\"main\"", "\"main\", \"alt\"");
    fs::write(&path, edited).unwrap();
    cx.update(|cx| AccountsStore::remove_account(&AccountId::of("alt"), cx).unwrap());
    cx.run_until_parked();
    assert_eq!(members(dir.path())[0].1, ["main"]);
}

#[gpui::test]
async fn a_rename_gives_up_and_says_so_when_setups_keep_changing_outside_mira(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main"], dir.path(), cx);
    let writes = Rc::new(Cell::new(0));
    let changing = cx.update(|cx| {
        let (path, writes) = (path.clone(), writes.clone());
        cx.observe_global::<SetupsStore>(move |_| {
            writes.set(writes.get() + 1);
            let text = fs::read_to_string(&path).unwrap();
            fs::write(
                &path,
                format!("{}{}", text.trim_end(), " ".repeat(writes.get())),
            )
            .unwrap();
        })
    });
    cx.update(|cx| {
        AccountsStore::save_account(Some(&AccountId::of("main")), draft("prime"), cx).unwrap();
    });
    cx.run_until_parked();
    cx.read(|cx| assert!(SetupsStore::read(cx).save_error().is_some()));
    assert_eq!(members(dir.path())[0].1, ["main"]);

    drop(changing);
    sync(&mut cx.to_async()).await.unwrap();
    assert_eq!(members(dir.path())[0].1, ["prime"]);
    cx.read(|cx| assert_eq!(SetupsStore::read(cx).save_error(), None));
}

#[gpui::test]
fn an_account_added_back_before_its_removal_is_saved_stays_in_its_setups(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main"], dir.path(), cx);
    cx.update(|cx| {
        AccountsStore::remove_account(&AccountId::of("main"), cx).unwrap();
        AccountsStore::save_account(None, draft("Main"), cx).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(members(dir.path())[0].1, ["main"]);
}

#[gpui::test]
fn usernames_stay_as_they_are_while_the_setups_cannot_be_read(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main"], dir.path(), cx);
    let path = dir.path().join("setups.json");
    let saved = fs::read_to_string(&path).unwrap();
    fs::write(&path, "{").unwrap();
    let main = AccountId::of("main");
    cx.update(|cx| {
        reload(cx);
        let renamed = AccountsStore::save_account(Some(&main), draft("prime"), cx);
        assert!(matches!(renamed, Err(SaveError::SetupsUnreadable)));
        let removed = AccountsStore::remove_account(&main, cx);
        assert!(matches!(removed, Err(SaveError::SetupsUnreadable)));
        AccountsStore::save_account(Some(&main), draft("Main"), cx).unwrap();
    });
    fs::write(&path, saved).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        reload(cx);
        AccountsStore::save_account(Some(&main), draft("prime"), cx).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(members(dir.path())[0].1, ["prime"]);
}

#[gpui::test]
async fn syncing_a_store_that_stays_unreadable_changes_nothing(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    fs::write(&path, "{ not json").unwrap();
    cx.update(|cx| install_from(dir.path(), cx));
    let generations = |cx: &gpui::TestAppContext| {
        cx.read(|cx| {
            let (accounts, setups) = (AccountsStore::read(cx), SetupsStore::read(cx));
            assert!(accounts.open_error().is_some() && setups.open_error().is_some());
            (accounts.generation(), setups.generation())
        })
    };
    let before = generations(cx);
    for _ in 0..3 {
        sync(&mut cx.to_async()).await.unwrap();
    }
    assert_eq!(generations(cx), before);

    fs::write(&path, r#"{"accounts":[]}"#).unwrap();
    sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| {
        assert_eq!(AccountsStore::read(cx).open_error(), None);
        assert_eq!(SetupsStore::read(cx).open_error(), None);
    });
}

fn take_in_outside_mira(account: &str, folder: &std::path::Path) {
    let path = folder.join("setups.json");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("\"main\"", &format!("\"main\", \"{account}\""));
    fs::write(&path, edited).unwrap();
}

#[gpui::test]
fn renames_made_after_an_edit_outside_mira_are_replayed_in_the_order_they_were_made(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main"], dir.path(), cx);
    cx.update(|cx| AccountsStore::save_account(None, draft("other"), cx).unwrap());
    cx.run_until_parked();
    take_in_outside_mira("other", dir.path());
    cx.update(|cx| {
        AccountsStore::save_account(Some(&AccountId::of("main")), draft("prime"), cx).unwrap();
        AccountsStore::save_account(Some(&AccountId::of("other")), draft("main"), cx).unwrap();
        AccountsStore::drain(cx);
    });
    cx.run_until_parked();
    assert_eq!(members(dir.path())[0].1, ["prime", "main"]);
    cx.read(|cx| assert_eq!(SetupsStore::read(cx).save_error(), None));
}

#[gpui::test]
fn quitting_right_after_a_rename_or_a_removal_still_reaches_setups_changed_outside_mira(
    cx: &mut gpui::TestAppContext,
) {
    for (renamed, expected) in [(true, vec!["main", "second"]), (false, vec!["main"])] {
        let dir = tempfile::tempdir().unwrap();
        setup_of(&["main"], dir.path(), cx);
        cx.update(|cx| AccountsStore::save_account(None, draft("alt"), cx).unwrap());
        cx.run_until_parked();
        take_in_outside_mira("alt", dir.path());
        let alt = AccountId::of("alt");
        cx.update(|cx| {
            if renamed {
                AccountsStore::save_account(Some(&alt), draft("second"), cx).unwrap();
            } else {
                AccountsStore::remove_account(&alt, cx).unwrap();
            }
            AccountsStore::drain(cx);
            SetupsStore::drain(cx);
        });
        assert_eq!(members(dir.path())[0].1, expected);
    }
}

#[gpui::test]
fn quitting_with_a_rename_left_for_setups_that_cannot_be_read_still_quits(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main"], dir.path(), cx);
    cx.update(|cx| AccountsStore::save_account(None, draft("alt"), cx).unwrap());
    cx.run_until_parked();
    let saved = fs::read_to_string(&path).unwrap();
    fs::write(&path, "{").unwrap();
    cx.update(|cx| {
        AccountsStore::save_account(Some(&AccountId::of("alt")), draft("second"), cx).unwrap();
        AccountsStore::drain(cx);
        SetupsStore::drain(cx);
        assert!(SetupsStore::read(cx).open_error().is_some());
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");

    fs::write(&path, saved.replace("\"main\"", "\"main\", \"alt\"")).unwrap();
    cx.update(|cx| install_from(dir.path(), cx));
    assert_eq!(members(dir.path())[0].1, ["main", "second"]);
}

#[gpui::test]
async fn a_sync_reads_a_file_again_once_its_permissions_allow_it(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main"], dir.path(), cx);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    cx.update(reload);
    cx.read(|cx| assert!(SetupsStore::read(cx).open_error().is_some()));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| {
        let store = SetupsStore::read(cx);
        assert_eq!(store.open_error(), None);
        assert!(store.setups()[0].has(&AccountId::of("main")));
    });
}

#[gpui::test]
fn an_edit_saves_over_a_file_whose_permissions_alone_changed(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("setups.json");
    setup_of(&["main"], dir.path(), cx);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    cx.update(|cx| {
        let id = SetupsStore::read(cx).setups()[0].id();
        SetupsStore::rename_setup(id, "Daily", cx).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(members(dir.path())[0].0, "Daily");
    cx.read(|cx| assert_eq!(SetupsStore::read(cx).save_error(), None));
}

fn rename(from: &str, to: &str, cx: &mut gpui::App) -> Result<AccountId, SaveError> {
    AccountsStore::save_account(Some(&AccountId::of(from)), draft(to), cx)
}

fn remove(username: &str, cx: &mut gpui::App) -> Result<(), SaveError> {
    AccountsStore::remove_account(&AccountId::of(username), cx)
}

fn add(username: &str, cx: &mut gpui::App) -> Result<AccountId, SaveError> {
    AccountsStore::save_account(None, draft(username), cx)
}

fn change_accounts_while_setups_are_blocked(
    usernames: &[&str],
    folder: &std::path::Path,
    change: fn(&mut gpui::App),
    cx: &mut gpui::TestAppContext,
) -> impl Drop + use<> {
    setup_of(usernames, folder, cx);
    let blocked = data_file::block_replacement(folder.join("setups.json"));
    cx.update(change);
    cx.run_until_parked();
    assert_eq!(members(folder)[0].1, usernames);
    assert_account_changes_are_refused(cx);
    blocked
}

fn assert_account_changes_are_refused(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        assert!(SetupsStore::read(cx).save_error().is_some());
        let last = AccountsStore::read(cx).accounts().last().unwrap().clone();
        let refused = [
            add("newcomer", cx).map(drop),
            rename(&last.username, "newcomer", cx).map(drop),
            remove(&last.username, cx),
        ];
        for refused in refused {
            assert!(matches!(refused, Err(SaveError::SetupsUnreadable)));
        }
    });
}

fn assert_saved(folder: &std::path::Path, expected: &[&str], cx: &mut gpui::TestAppContext) {
    assert_eq!(members(folder)[0].1, expected);
    assert!(!folder.join("setups-pending.json").exists());
    cx.read(|cx| {
        let store = SetupsStore::read(cx);
        assert_eq!((store.open_error(), store.save_error()), (None, None));
        let shown = store.setups()[0].members.iter().map(AccountId::as_str);
        assert_eq!(shown.collect::<Vec<_>>(), expected);
    });
}

#[gpui::test]
async fn a_rename_the_setups_could_not_take_reaches_them_on_the_next_sync(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main", "alt"],
        dir.path(),
        |cx| drop(rename("main", "prime", cx).unwrap()),
        cx,
    );
    assert!(sync(&mut cx.to_async()).await.is_err());
    assert_account_changes_are_refused(cx);

    drop(blocked);
    sync(&mut cx.to_async()).await.unwrap();
    assert_saved(dir.path(), &["prime", "alt"], cx);
}

#[gpui::test]
async fn a_rename_the_setups_could_not_take_reaches_them_after_a_restart(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main", "alt"],
        dir.path(),
        |cx| drop(rename("main", "prime", cx).unwrap()),
        cx,
    );
    cx.update(|cx| {
        install_from(dir.path(), cx);
        assert!(SetupsStore::read(cx).open_error().is_some());
    });
    assert_account_changes_are_refused(cx);
    assert!(sync(&mut cx.to_async()).await.is_err());
    assert_account_changes_are_refused(cx);
    cx.update(|cx| install_from(dir.path(), cx));
    drop(blocked);

    let reopened = SetupsStore::open(dir.path().join("setups.json"));
    assert_eq!(reopened.open_error(), None);
    assert_eq!(members(dir.path())[0].1, ["prime", "alt"]);
    cx.update(|cx| install_from(dir.path(), cx));
    assert_saved(dir.path(), &["prime", "alt"], cx);
}

#[gpui::test]
async fn setups_blocked_at_startup_take_the_rename_once_they_can_be_saved(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main"],
        dir.path(),
        |cx| drop(rename("main", "prime", cx).unwrap()),
        cx,
    );
    cx.update(|cx| install_from(dir.path(), cx));
    drop(blocked);
    sync(&mut cx.to_async()).await.unwrap();
    assert_saved(dir.path(), &["prime"], cx);
}

#[gpui::test]
async fn a_removal_the_setups_could_not_take_reaches_them_before_the_username_is_used_again(
    cx: &mut gpui::TestAppContext,
) {
    for restarted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let blocked = change_accounts_while_setups_are_blocked(
            &["main", "alt"],
            dir.path(),
            |cx| remove("main", cx).unwrap(),
            cx,
        );
        cx.update(|cx| {
            assert!(matches!(add("main", cx), Err(SaveError::SetupsUnreadable)));
        });
        drop(blocked);
        if restarted {
            cx.update(|cx| install_from(dir.path(), cx));
        } else {
            sync(&mut cx.to_async()).await.unwrap();
        }
        assert_saved(dir.path(), &["alt"], cx);

        cx.update(|cx| add("main", cx).unwrap());
        cx.run_until_parked();
        cx.update(|cx| install_from(dir.path(), cx));
        assert_saved(dir.path(), &["alt"], cx);
    }
}

#[gpui::test]
fn an_edit_carries_a_rename_the_setups_could_not_take(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main"],
        dir.path(),
        |cx| drop(rename("main", "prime", cx).unwrap()),
        cx,
    );
    let call = |name: &str, cx: &mut gpui::TestAppContext| {
        cx.update(|cx| {
            let id = SetupsStore::read(cx).setups()[0].id();
            SetupsStore::rename_setup(id, name, cx).unwrap();
        });
        cx.run_until_parked();
    };
    call("Refused", cx);
    assert_eq!(
        members(dir.path()),
        [("New setup".into(), vec!["main".into()])]
    );
    assert_account_changes_are_refused(cx);

    drop(blocked);
    call("Daily", cx);
    assert_eq!(members(dir.path())[0].0, "Daily");
    assert_saved(dir.path(), &["prime"], cx);
}

#[gpui::test]
fn every_change_made_while_the_setups_are_blocked_outlives_a_crash(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main", "other", "third"],
        dir.path(),
        |cx| {
            rename("main", "prime", cx).unwrap();
            rename("other", "main", cx).unwrap();
            remove("third", cx).unwrap();
            AccountsStore::drain(cx);
        },
        cx,
    );
    drop(blocked);
    cx.update(|cx| install_from(dir.path(), cx));
    assert_saved(dir.path(), &["prime", "main"], cx);
}

#[gpui::test]
async fn changes_the_setups_took_right_before_a_crash_are_not_made_twice(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = change_accounts_while_setups_are_blocked(
        &["main", "other"],
        dir.path(),
        |cx| {
            rename("main", "prime", cx).unwrap();
            rename("other", "main", cx).unwrap();
        },
        cx,
    );
    assert!(sync(&mut cx.to_async()).await.is_err());
    let pending = dir.path().join("setups-pending.json");
    let unsaved = fs::read(&pending).unwrap();
    drop(blocked);
    sync(&mut cx.to_async()).await.unwrap();
    assert_saved(dir.path(), &["prime", "main"], cx);

    fs::write(&pending, unsaved).unwrap();
    cx.update(|cx| install_from(dir.path(), cx));
    assert_saved(dir.path(), &["prime", "main"], cx);
}

#[gpui::test]
fn quitting_while_the_setups_are_blocked_still_quits_and_keeps_the_change(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main"], dir.path(), cx);
    let blocked = data_file::block_replacement(dir.path().join("setups.json"));
    cx.update(|cx| drop(rename("main", "prime", cx).unwrap()));
    cx.quit();
    drop(blocked);
    SetupsStore::open(dir.path().join("setups.json"));
    assert_eq!(members(dir.path())[0].1, ["prime"]);
}

#[gpui::test]
fn renaming_an_account_in_no_setup_writes_no_setups(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        install_from(dir.path(), cx);
        account_settings::init(dir.path().join("characters"), cx);
        add("main", cx).unwrap();
    });
    cx.run_until_parked();
    cx.update(|cx| drop(rename("main", "prime", cx).unwrap()));
    cx.run_until_parked();
    assert!(!dir.path().join("setups.json").exists());
    assert!(!dir.path().join("setups-pending.json").exists());
}
