use std::{cell::Cell, fs, os::unix::fs::PermissionsExt as _, rc::Rc};

use super::READS;
use crate::{
    accounts::{
        AccountId, Accounts, AccountsStore, Draft, account_settings, install_from, setups::SetupId,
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

fn new_setup(cx: &mut gpui::App) -> SetupId {
    let (id, _) = AccountsStore::save_setup(None, "New setup", |_| {}, cx).unwrap();
    id
}

#[gpui::test]
fn unreadable_files_are_protected_until_reload(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| install_from(dir.path(), cx));
    fs::write(&path, "{").unwrap();
    cx.update(new_setup);
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(AccountsStore::read(cx).open_error().is_some());
        assert!(AccountsStore::read(cx).save_error().is_some());
        assert!(AccountsStore::save_setup(None, "Other", |_| {}, cx).is_err());
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
    fs::remove_file(&path).unwrap();
    cx.update(AccountsStore::reload);
    cx.read(|cx| assert!(AccountsStore::read(cx).open_error().is_none()));
    cx.update(new_setup);
    cx.run_until_parked();
    assert_eq!(Accounts::open(&path).unwrap().setups().list().len(), 1);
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
    let saved = Accounts::open(dir.path().join("accounts.json")).unwrap();
    cx.read(|cx| assert_eq!(AccountsStore::read(cx).accounts(), saved.list()));
}

#[gpui::test]
fn quit_drains_pending_edits_in_order(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        let id = new_setup(cx);
        AccountsStore::save_setup(Some(id), "Daily", |_| {}, cx).unwrap();
        assert_eq!(AccountsStore::read(cx).setup(id).unwrap().name, "Daily");
        id
    });
    cx.quit();
    let saved = Accounts::open(dir.path().join("accounts.json")).unwrap();
    assert_eq!(saved.setups().get(id).unwrap().name, "Daily");
}

#[gpui::test]
fn an_external_change_refreshes_the_setups_for_the_next_edit(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        new_setup(cx)
    });
    cx.run_until_parked();
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    cx.update(|cx| AccountsStore::save_setup(Some(id), "Stale", |_| {}, cx).unwrap());
    cx.run_until_parked();
    cx.update(|cx| {
        let store = AccountsStore::read(cx);
        assert_eq!(
            store.save_error().unwrap(),
            "accounts.json changed outside Mira, so this change wasn't saved. Try again."
        );
        assert_eq!(store.setup(id).unwrap().name, "External");
        new_setup(cx);
    });
    cx.run_until_parked();
    let reopened = Accounts::open(&path).unwrap();
    assert_eq!(reopened.setups().get(id).unwrap().name, "External");
    assert_eq!(reopened.setups().list().len(), 2);
    assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_none()));
}

#[gpui::test]
fn a_failed_write_rolls_back_dependent_edits_and_allows_retry(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        new_setup(cx)
    });
    cx.run_until_parked();
    let original = fs::read(&path).unwrap();
    let failures = Rc::new(Cell::new(0));
    let blocked = data_file::block_replacement(&path);
    cx.update(|cx| {
        for _ in 0..2 {
            let failures = failures.clone();
            AccountsStore::duplicate_setup(id, cx).unwrap();
            AccountsStore::after_save(cx, |_| panic!("the save failed"));
            AccountsStore::on_failure(cx, move |_, _| failures.set(failures.get() + 1));
        }
        assert_eq!(AccountsStore::read(cx).setups().len(), 3);
    });
    cx.run_until_parked();
    assert_eq!(failures.get(), 2);
    assert_eq!(fs::read(&path).unwrap(), original);
    drop(blocked);
    cx.update(|cx| {
        let store = AccountsStore::read(cx);
        assert!(store.save_error().is_some());
        let saved = Accounts::open(&path).unwrap();
        assert_eq!(store.setups(), saved.setups().list());
        AccountsStore::save_setup(Some(id), "Retry", |_| {}, cx).unwrap();
    });
    cx.run_until_parked();
    let reopened = Accounts::open(&path).unwrap();
    assert_eq!(reopened.setups().list().len(), 1);
    assert_eq!(reopened.setups().get(id).unwrap().name, "Retry");
    assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_none()));
}

#[gpui::test]
async fn a_sync_picks_up_an_external_change_and_leaves_unchanged_files_unread(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let id = cx.update(|cx| {
        install_from(dir.path(), cx);
        new_setup(cx)
    });
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    let before = (
        READS.get(),
        cx.read(|cx| AccountsStore::read(cx).generation()),
    );
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    let after = (
        READS.get(),
        cx.read(|cx| AccountsStore::read(cx).generation()),
    );
    assert_eq!(after, before);

    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| {
        let store = AccountsStore::read(cx);
        assert_eq!(store.setup(id).unwrap().name, "External");
        assert_ne!(store.generation(), before.1);
    });
}

#[gpui::test]
fn every_action_added_to_one_edit_runs(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let ran = Rc::new(Cell::new((0, 0)));
    let edit = |name, cx: &mut gpui::App| {
        AccountsStore::save_setup(None, name, |_| {}, cx).unwrap();
        for _ in 0..2 {
            let (saved, failed) = (ran.clone(), ran.clone());
            AccountsStore::after_save(cx, move |_| saved.set((saved.get().0 + 1, saved.get().1)));
            AccountsStore::on_failure(cx, move |_, _| {
                failed.set((failed.get().0, failed.get().1 + 1));
            });
        }
    };
    cx.update(|cx| {
        install_from(dir.path(), cx);
        edit("Daily", cx);
    });
    cx.run_until_parked();
    assert_eq!(ran.get(), (2, 0));
    let blocked = data_file::block_replacement(&path);
    cx.update(|cx| edit("Bosses", cx));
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
        AccountsStore::save_setup(None, "New setup", |setup| setup.members = members, cx).unwrap();
    });
    cx.run_until_parked();
    for name in usernames {
        fs::create_dir_all(folder.join("characters").join(name)).unwrap();
    }
}

type Held = (Vec<String>, String, Vec<String>);

fn held(accounts: &Accounts) -> Held {
    let [setup] = accounts.setups().list() else {
        panic!("one setup is saved: {:?}", accounts.setups());
    };
    (
        accounts.list().iter().map(|a| a.username.clone()).collect(),
        setup.name.clone(),
        setup
            .members
            .iter()
            .map(|m| m.as_str().to_owned())
            .collect(),
    )
}

fn assert_held(
    folder: &std::path::Path,
    usernames: &[&str],
    setup: &str,
    members: &[&str],
    cx: &gpui::TestAppContext,
) {
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let expected: Held = (owned(usernames), setup.to_owned(), owned(members));
    assert_eq!(
        held(&Accounts::open(folder.join("accounts.json")).unwrap()),
        expected
    );
    cx.read(|cx| assert_eq!(held(AccountsStore::read(cx).loaded().unwrap()), expected));
}

fn rename(from: &str, to: &str, cx: &mut gpui::App) {
    AccountsStore::save_account(Some(&AccountId::of(from)), draft(to), cx).unwrap();
}

fn remove(username: &str, cx: &mut gpui::App) {
    AccountsStore::remove_account(&AccountId::of(username), cx).unwrap();
}

#[gpui::test]
fn quit_finishes_character_writes_and_the_moves_queued_by_account_saves(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main", "alt"], dir.path(), cx);
    cx.update(|cx| {
        for name in ["main", "alt"] {
            account_settings::change(&AccountId::of(name), cx, |s| {
                s.options.frame_rate = Some(48)
            });
        }
        rename("main", "prime", cx);
        remove("alt", cx);
    });
    cx.quit();
    let characters = dir.path().join("characters");
    let prime = data_file::read_json::<account_settings::AccountSettings>(
        &characters.join("prime/settings.json"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(prime.options.frame_rate, Some(48));
    assert!(!characters.join("main").exists());
    assert!(!characters.join("alt").exists());
}

#[gpui::test]
fn an_account_and_its_setups_change_together_or_not_at_all(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let characters = dir.path().join("characters");
    setup_of(&["main", "other", "third"], dir.path(), cx);
    let change = |cx: &mut gpui::TestAppContext| {
        cx.update(|cx| {
            rename("main", "prime", cx);
            rename("other", "main", cx);
            remove("third", cx);
        });
        cx.run_until_parked();
    };

    let blocked = data_file::block_replacement(dir.path().join("accounts.json"));
    change(cx);
    drop(blocked);
    let before = ["main", "other", "third"];
    assert_held(dir.path(), &before, "New setup", &before, cx);
    assert!(before.iter().all(|name| characters.join(name).exists()));
    assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_some()));

    change(cx);
    let after = ["prime", "main"];
    assert_held(dir.path(), &after, "New setup", &after, cx);
    assert!(after.iter().all(|name| characters.join(name).exists()));
    assert!(!characters.join("other").exists() && !characters.join("third").exists());
    assert_eq!(cx.read(|cx| AccountsStore::read(cx).save_error()), None);
}

#[gpui::test]
fn an_account_change_never_replaces_a_file_that_changed_outside_mira(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    setup_of(&["main", "alt"], dir.path(), cx);
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    cx.update(|cx| rename("main", "prime", cx));
    cx.run_until_parked();
    assert_held(
        dir.path(),
        &["main", "alt"],
        "External",
        &["main", "alt"],
        cx,
    );
    assert!(cx.read(|cx| AccountsStore::read(cx).save_error().is_some()));

    cx.update(|cx| rename("main", "prime", cx));
    cx.run_until_parked();
    assert_held(
        dir.path(),
        &["prime", "alt"],
        "External",
        &["prime", "alt"],
        cx,
    );
}

#[gpui::test]
fn retry_removes_only_folders_whose_accounts_are_still_gone(cx: &mut gpui::TestAppContext) {
    use crate::settings::save::SaveState;

    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main", "alt", "manual"], dir.path(), cx);
    let root = dir.path().join("characters");
    let saved = r#"{"options":{"frameRate":24}}"#;
    let locks = ["main", "alt", "manual"].map(|name| {
        let path = root.join(name).join("settings.json");
        fs::write(&path, saved).unwrap();
        data_file::block_replacement(path)
    });
    cx.update(|cx| {
        remove("main", cx);
        remove("alt", cx);
        remove("manual", cx);
    });
    cx.run_until_parked();
    assert!(matches!(
        cx.read(account_settings::save_state),
        SaveState::Failed(_)
    ));
    cx.update(|cx| {
        account_settings::change(&AccountId::of("manual"), cx, |s| {
            s.options.frame_rate = Some(48)
        });
    });
    cx.run_until_parked();
    drop(locks);
    cx.update(|cx| AccountsStore::save_account(None, draft("Main"), cx))
        .unwrap();
    cx.run_until_parked();
    let path = dir.path().join("accounts.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    cx.update(AccountsStore::reload);
    cx.update(account_settings::retry);
    cx.run_until_parked();
    assert!(root.join("main/settings.json").is_file());
    assert!(root.join("alt/settings.json").is_file());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    cx.update(AccountsStore::reload);
    cx.update(account_settings::retry);
    cx.run_until_parked();
    assert_eq!(cx.read(account_settings::save_state), SaveState::Saved);
    let rate = |name: &str| {
        cx.read(|cx| {
            account_settings::get(&AccountId::of(name), cx)
                .options
                .frame_rate
        })
    };
    assert_eq!(rate("manual"), Some(48));
    assert_eq!(rate("main"), Some(24));
    assert_eq!(
        fs::read_to_string(root.join("main/settings.json")).unwrap(),
        saved
    );
    assert!(root.join("manual/settings.json").is_file());
    assert!(!root.join("alt").exists());
}

fn fail_to_remove_alice(root: &std::path::Path, cx: &mut gpui::TestAppContext) {
    use crate::settings::save::SaveState;

    let folder = root.join("alice");
    fs::write(
        folder.join("settings.json"),
        r#"{"options":{"frameRate":24}}"#,
    )
    .unwrap();
    fs::create_dir(folder.join("shared-objects")).unwrap();
    fs::write(folder.join("shared-objects/game.sol"), "game data").unwrap();
    let _locked = data_file::block_replacement(&folder);
    cx.update(|cx| remove("alice", cx));
    cx.run_until_parked();
    assert!(matches!(
        cx.read(account_settings::save_state),
        SaveState::Failed(_)
    ));
}

fn readd_alice(root: &std::path::Path, cx: &mut gpui::TestAppContext) {
    fail_to_remove_alice(root, cx);
    cx.update(|cx| AccountsStore::save_account(None, draft("alice"), cx))
        .unwrap();
    cx.run_until_parked();
}

#[gpui::test]
fn a_successful_edit_clears_the_warning_while_retry_waits_for_an_account_save(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::save::SaveProblemsChanged;

    let dir = tempfile::tempdir().unwrap();
    setup_of(&["alice"], dir.path(), cx);
    let alice = AccountId::of("alice");
    let file = dir.path().join("characters/alice/settings.json");
    fs::write(&file, "{}").unwrap();
    let locked = data_file::block_replacement(&file);
    let warning = Rc::new(Cell::new(false));
    let _watch = cx.update(|cx| {
        let warning = warning.clone();
        cx.observe_global::<SaveProblemsChanged>(move |cx| {
            warning.set(account_settings::save_state(cx).problem().is_some());
        })
    });
    cx.update(|cx| account_settings::change(&alice, cx, |s| s.options.frame_rate = Some(30)));
    cx.run_until_parked();
    assert!(warning.get());
    drop(locked);

    // Deliver the account save callbacks only after the character write finishes.
    let callbacks = cx.update(|cx| {
        AccountsStore::save_setup(None, "Other", |_| {}, cx).unwrap();
        account_settings::retry(cx);
        std::mem::take(&mut AccountsStore::latest(cx).on_save)
    });
    cx.update(|cx| account_settings::change(&alice, cx, |s| s.options.frame_rate = Some(60)));
    cx.run_until_parked();
    cx.update(|cx| {
        for callback in callbacks {
            callback(cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| account_settings::get(&alice, cx).options.frame_rate),
        Some(60)
    );
    assert!(!warning.get());
}

#[gpui::test]
fn retry_waits_for_pending_renames_to_move_restored_folders_and_unsaved_edits(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::save::SaveState;

    let dir = tempfile::tempdir().unwrap();
    setup_of(&["alice", "alt"], dir.path(), cx);
    let root = dir.path().join("characters");
    readd_alice(&root, cx);
    let alt = root.join("alt/settings.json");
    fs::write(&alt, "{}").unwrap();
    let locked = data_file::block_replacement(&alt);
    cx.update(|cx| {
        account_settings::change(&AccountId::of("alt"), cx, |s| {
            s.options.frame_rate = Some(48)
        });
    });
    cx.run_until_parked();
    drop(locked);
    cx.update(|cx| {
        rename("alice", "bob", cx);
        account_settings::retry(cx);
        assert!(matches!(
            account_settings::save_state(cx),
            SaveState::Retrying(_)
        ));
        rename("alt", "second", cx);
    });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(root.join("bob/shared-objects/game.sol")).unwrap(),
        "game data"
    );
    assert!(!root.join("alice").exists() && !root.join("alt").exists());
    assert_eq!(cx.read(account_settings::save_state), SaveState::Saved);
    for (name, fps) in [("bob", 24), ("second", 48)] {
        let saved = cx.read(|cx| account_settings::get(&AccountId::of(name), cx));
        assert_eq!(saved.options.frame_rate, Some(fps));
        assert_eq!(
            data_file::read_json(&root.join(name).join("settings.json")).unwrap(),
            Some(saved)
        );
    }
}

#[gpui::test]
fn retry_restores_the_settings_when_a_rename_keeps_the_destination_folder(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    setup_of(&["alice", "alt"], dir.path(), cx);
    let root = dir.path().join("characters");
    fail_to_remove_alice(&root, cx);
    cx.update(|cx| {
        rename("alt", "alice", cx);
        account_settings::retry(cx);
    });
    cx.run_until_parked();
    let saved = cx.read(|cx| account_settings::get(&AccountId::of("alice"), cx));
    assert_eq!(saved.options.frame_rate, Some(24));
    assert!(root.join("alice/shared-objects/game.sol").is_file());
    assert!(root.join("alt").is_dir());
}

#[gpui::test]
fn retry_keeps_the_character_folder_when_an_account_rename_rolls_back(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::save::SaveState;

    let dir = tempfile::tempdir().unwrap();
    setup_of(&["alice"], dir.path(), cx);
    let root = dir.path().join("characters");
    readd_alice(&root, cx);
    let _blocked = data_file::block_replacement(dir.path().join("accounts.json"));
    cx.update(|cx| {
        rename("alice", "bob", cx);
        account_settings::retry(cx);
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let accounts = AccountsStore::read(cx);
        assert!(accounts.save_error().is_some());
        assert!(accounts.account(&AccountId::of("alice")).is_some());
    });
    assert!(matches!(
        cx.read(account_settings::save_state),
        SaveState::Failed(_)
    ));
    cx.update(account_settings::retry);
    cx.run_until_parked();
    assert_eq!(cx.read(account_settings::save_state), SaveState::Saved);
    let saved = cx.read(|cx| account_settings::get(&AccountId::of("alice"), cx));
    assert_eq!(saved.options.frame_rate, Some(24));
    assert_eq!(
        fs::read_to_string(root.join("alice/shared-objects/game.sol")).unwrap(),
        "game data"
    );
    assert!(!root.join("bob").exists());
}

#[gpui::test]
fn an_account_added_back_before_its_removal_is_saved_keeps_its_settings(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("characters/main");
    setup_of(&["main"], dir.path(), cx);
    cx.update(|cx| {
        remove("main", cx);
        AccountsStore::save_account(None, draft("Main"), cx).unwrap();
    });
    cx.run_until_parked();
    assert_held(dir.path(), &["Main"], "New setup", &[], cx);
    assert!(settings.exists());

    cx.update(|cx| remove("main", cx));
    cx.run_until_parked();
    assert!(!settings.exists());
}

#[gpui::test]
async fn syncing_a_store_that_stays_unreadable_changes_nothing(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    fs::write(&path, "{ not json").unwrap();
    cx.update(|cx| install_from(dir.path(), cx));
    let generation = |cx: &gpui::TestAppContext| {
        cx.read(|cx| {
            let store = AccountsStore::read(cx);
            assert!(store.open_error().is_some());
            store.generation()
        })
    };
    let before = generation(cx);
    for _ in 0..3 {
        AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    }
    assert_eq!(generation(cx), before);

    fs::write(&path, r#"{"version":2,"accounts":[],"setups":[]}"#).unwrap();
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| assert_eq!(AccountsStore::read(cx).open_error(), None));
}

#[gpui::test]
async fn a_sync_reads_a_file_again_once_its_permissions_allow_it(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    setup_of(&["main"], dir.path(), cx);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    cx.update(AccountsStore::reload);
    cx.read(|cx| assert!(AccountsStore::read(cx).open_error().is_some()));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    AccountsStore::sync(&mut cx.to_async()).await.unwrap();
    cx.read(|cx| {
        let store = AccountsStore::read(cx);
        assert_eq!(store.open_error(), None);
        assert!(store.setups()[0].has(&AccountId::of("main")));
    });
}

#[gpui::test]
fn an_edit_saves_over_a_file_whose_permissions_alone_changed(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    setup_of(&["main"], dir.path(), cx);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    cx.update(|cx| {
        let id = AccountsStore::read(cx).setups()[0].id();
        AccountsStore::save_setup(Some(id), "Daily", |_| {}, cx).unwrap();
    });
    cx.run_until_parked();
    assert_held(dir.path(), &["main"], "Daily", &["main"], cx);
    cx.read(|cx| assert_eq!(AccountsStore::read(cx).save_error(), None));
}

#[gpui::test(iterations = 10)]
async fn sync_keeps_a_flush_failure_when_another_sync_reloads_first(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    setup_of(&["main"], dir.path(), cx);
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("New setup", "External");
    fs::write(&path, edited).unwrap();
    cx.update(|cx| rename("main", "prime", cx));
    let mut app = cx.to_async();
    assert!(AccountsStore::sync(&mut app).await.is_err());
    assert_held(dir.path(), &["main"], "External", &["main"], cx);
}

#[gpui::test]
fn saving_a_mode_with_a_rename_preserves_the_character_settings(cx: &mut gpui::TestAppContext) {
    use account_settings::{AccountSettings, ClientMode};

    let dir = tempfile::tempdir().unwrap();
    setup_of(&["main", "alt"], dir.path(), cx);
    cx.update(|cx| {
        for (name, fps) in [("main", 24), ("alt", 30), ("existing", 48)] {
            account_settings::change(&AccountId::of(name), cx, move |s| {
                s.options.frame_rate = Some(fps)
            });
        }
        for (from, to) in [("main", "renamed"), ("alt", "existing")] {
            AccountsStore::save_account(
                Some(&AccountId::of(from)),
                Draft {
                    client_mode: Some(ClientMode::Headless),
                    ..draft(to)
                },
                cx,
            )
            .unwrap();
        }
    });
    cx.run_until_parked();
    for (name, fps, mode) in [
        ("renamed", 24, ClientMode::Headless),
        ("existing", 48, ClientMode::Headless),
        ("alt", 30, ClientMode::Headed),
    ] {
        let path = dir
            .path()
            .join("characters")
            .join(name)
            .join("settings.json");
        let saved = data_file::read_json::<AccountSettings>(&path)
            .unwrap()
            .unwrap();
        assert_eq!(saved.client_mode, mode);
        assert_eq!(saved.options.frame_rate, Some(fps));
    }
}
