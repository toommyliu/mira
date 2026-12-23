use std::{fs, os::unix::fs::PermissionsExt as _};

use super::{setups::Setups, *};

fn install(path: &Path, cx: &mut gpui::App) {
    install_from(path.parent().unwrap(), cx);
    account_settings::init(path.with_extension("characters"), cx);
}

fn draft(username: &str) -> Draft {
    Draft {
        username: username.into(),
        password: "secret".into(),
        ..Draft::default()
    }
}

#[test]
fn debug_output_hides_the_password() {
    let draft = draft("Artix");
    let account = Account {
        name: draft.name.clone(),
        username: draft.username.clone(),
        password: draft.password.clone(),
        server: None,
    };
    for debugged in [format!("{draft:?}"), format!("{account:?}")] {
        assert!(debugged.contains("Artix"), "{debugged}");
        assert!(!debugged.contains("secret"), "{debugged}");
    }
}

#[gpui::test]
fn saved_accounts_come_back_after_a_restart_in_a_file_only_the_owner_can_read(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        AccountsStore::save_account(
            None,
            Draft {
                name: " Farmer ".into(),
                username: " player1 ".into(),
                password: " pass word ".into(),
                server: Some(" Twilly ".into()),
            },
            cx,
        )
        .unwrap();
        AccountsStore::save_account(None, draft("player2"), cx).unwrap();
    });
    cx.run_until_parked();
    let reopened = Accounts::open(path.clone()).unwrap();
    assert_eq!(
        reopened.list(),
        [
            Account {
                name: "Farmer".into(),
                username: "player1".into(),
                password: " pass word ".into(),
                server: Some("Twilly".into()),
            },
            Account {
                name: "player2".into(),
                username: "player2".into(),
                password: "secret".into(),
                server: None,
            },
        ]
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_username_belongs_to_one_account_whatever_its_case() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let mut accounts = Accounts::open(path.clone()).unwrap();
    let first = accounts.save(None, draft("Player1")).unwrap();
    let second = accounts.save(None, draft("player2")).unwrap();
    assert_eq!(
        accounts
            .save(None, draft("PLAYER1"))
            .unwrap_err()
            .to_string(),
        "You've already added PLAYER1. Edit that account instead."
    );
    assert!(matches!(
        accounts.save(Some(&second), draft("player1")),
        Err(Invalid::Taken(_))
    ));
    let renamed = accounts.save(Some(&first), draft("player1")).unwrap();
    assert_eq!(renamed, first);
    assert_eq!(accounts.list().len(), 2);
    assert_eq!(accounts.list()[0].username, "player1");
    accounts.remove(&first);
    assert_eq!(accounts.list().len(), 1);
}

#[gpui::test]
fn a_change_applies_only_to_the_chosen_accounts(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        let first = AccountsStore::save_account(None, draft("player1"), cx).unwrap();
        let second = AccountsStore::save_account(None, draft("player2"), cx).unwrap();
        AccountsStore::save_account(None, draft("player3"), cx).unwrap();
        AccountsStore::change_accounts(
            &HashSet::from([first.clone(), second]),
            Change {
                server: Some(Some(" Twig ".into())),
            },
            cx,
        )
        .unwrap();
        AccountsStore::change_accounts(
            &HashSet::from([first]),
            Change {
                server: Some(Some(" ".into())),
            },
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    let saved: Vec<_> = Accounts::open(path.clone())
        .unwrap()
        .list()
        .iter()
        .map(|account| account.server.clone())
        .collect();
    assert_eq!(saved, [None, Some("Twig".into()), None]);
}

#[test]
fn an_account_needs_a_username_and_password() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let mut accounts = Accounts::open(path.clone()).unwrap();
    assert!(matches!(
        accounts.save(None, draft("  ")),
        Err(Invalid::NoUsername)
    ));
    let no_password = Draft {
        password: String::new(),
        ..draft("player1")
    };
    assert!(matches!(
        accounts.save(None, no_password),
        Err(Invalid::NoPassword)
    ));
    assert!(accounts.list().is_empty());
    assert!(!path.exists());
}

#[gpui::test]
fn renaming_or_removing_an_account_updates_its_setups(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        let main = AccountsStore::save_account(None, draft("main"), cx).unwrap();
        let alt = AccountsStore::save_account(None, draft("alt1"), cx).unwrap();
        SetupsStore::create_setup(vec![main.clone(), alt.clone()], Vec::new(), cx).unwrap();
        SetupsStore::create_setup(vec![alt.clone()], Vec::new(), cx).unwrap();
        AccountsStore::save_account(Some(&alt), draft("Alt-One"), cx).unwrap();
        AccountsStore::remove_account(&main, cx).unwrap();
    });
    cx.run_until_parked();
    let saved = Setups::open(dir.path().join("setups.json")).unwrap();
    let members: Vec<_> = saved.list().iter().map(|setup| &setup.members).collect();
    let renamed = vec![AccountId::of("alt-one")];
    assert_eq!(members, [&renamed, &renamed]);
}

#[gpui::test]
fn quitting_right_after_a_rename_still_saves_it_in_the_setups(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        let alt = AccountsStore::save_account(None, draft("alt1"), cx).unwrap();
        SetupsStore::create_setup(vec![alt.clone()], Vec::new(), cx).unwrap();
        AccountsStore::save_account(Some(&alt), draft("alt2"), cx).unwrap();
    });
    cx.quit();
    let saved = Setups::open(dir.path().join("setups.json")).unwrap();
    assert_eq!(saved.list()[0].members, [AccountId::of("alt2")]);
}

#[gpui::test]
fn setup_fields_an_older_mira_left_are_ignored_and_gone_after_the_next_save(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    fs::write(
        &path,
        r#"{"accounts":[],"setups":[{"name":"Old","members":[]}],"nextSetupId":4}"#,
    )
    .unwrap();
    Setups::default().save(&dir.path().join("setups.json"));
    cx.update(|cx| {
        install(&path, cx);
        AccountsStore::save_account(None, draft("main"), cx).unwrap();
        assert!(SetupsStore::read(cx).setups().is_empty());
    });
    cx.run_until_parked();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let keys: Vec<_> = saved.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["accounts"]);
}

#[test]
fn a_file_that_cant_be_read_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    fs::write(&path, "{ not json").unwrap();
    assert!(Accounts::open(path.clone()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
}
