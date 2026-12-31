use std::{fs, os::unix::fs::PermissionsExt as _};

use super::*;
use crate::accounts::setups::SetupId;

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
    let account = Account {
        custom_name: None,
        username: "Artix".into(),
        password: "secret".into(),
        server: None,
    };
    let debugged = format!("{account:?}");
    assert!(debugged.contains("Artix"), "{debugged}");
    assert!(!debugged.contains("secret"), "{debugged}");
}

#[gpui::test]
fn saved_accounts_come_back_after_a_restart_in_a_file_only_the_owner_can_read(
    cx: &mut gpui::TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        let id = AccountsStore::save_account(
            None,
            Draft {
                username: " player1 ".into(),
                password: " pass word ".into(),
                server: Some(" Twilly ".into()),
                client_mode: None,
            },
            cx,
        )
        .unwrap();
        AccountsStore::set_display_name(&id, " Farmer ", cx).unwrap();
        AccountsStore::save_account(None, draft("player2"), cx).unwrap();
    });
    cx.run_until_parked();
    let reopened = Accounts::open(path.clone()).unwrap();
    assert_eq!(
        reopened.list(),
        [
            Account {
                custom_name: Some("Farmer".into()),
                username: "player1".into(),
                password: " pass word ".into(),
                server: Some("Twilly".into()),
            },
            Account {
                custom_name: None,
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
fn only_custom_display_names_survive_a_username_change() {
    let file = br#"{
        "version": 2,
        "accounts": [
            {"username": "player", "name": "player", "password": "p"},
            {"username": "alt", "name": "Alt", "password": "q"}
        ],
        "setups": []
    }"#;
    let mut accounts = Accounts::parse(file).unwrap();
    for (old, new) in [("player", "new-player"), ("alt", "new-alt")] {
        let id = AccountId::of(old);
        let mut draft = Draft::of(accounts.get(&id).unwrap());
        draft.username = new.into();
        accounts.save(Some(&id), draft).unwrap();
    }
    let encoded = accounts.encode().unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(
        saved["accounts"],
        serde_json::json!([
            {"username": "new-player", "password": "p"},
            {"username": "new-alt", "name": "Alt", "password": "q"}
        ])
    );
    let reopened = Accounts::parse(&encoded).unwrap();
    assert_eq!(reopened.list()[0].display_name(), "new-player");
    assert_eq!(reopened.list()[1].display_name(), "Alt");
}

#[test]
fn blank_and_matching_names_are_omitted_on_save() {
    let mut accounts = Accounts::default();
    for (username, name) in [("one", "  "), ("two", " two ")] {
        let id = accounts.save(None, draft(username)).unwrap();
        accounts.set_display_name(&id, "Alias").unwrap();
        accounts.set_display_name(&id, name).unwrap();
    }
    let saved: serde_json::Value = serde_json::from_slice(&accounts.encode().unwrap()).unwrap();
    for account in saved["accounts"].as_array().unwrap() {
        assert!(account.get("name").is_none());
    }
}

#[test]
fn a_username_belongs_to_one_account_whatever_its_case() {
    let mut accounts = Accounts::default();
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
        AccountsStore::set_server(
            &HashSet::from([first.clone(), second]),
            Some(" Twig ".into()),
            cx,
        )
        .unwrap();
        AccountsStore::set_server(&HashSet::from([first]), Some(" ".into()), cx).unwrap();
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
    let mut accounts = Accounts::default();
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
}

#[gpui::test]
fn renaming_or_removing_an_account_updates_its_setups(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    cx.update(|cx| {
        install(&path, cx);
        let main = AccountsStore::save_account(None, draft("main"), cx).unwrap();
        let alt = AccountsStore::save_account(None, draft("alt1"), cx).unwrap();
        let both = vec![main.clone(), alt.clone()];
        AccountsStore::save_setup(None, "Daily", |setup| setup.members = both, cx).unwrap();
        AccountsStore::save_setup(None, "Bosses", |setup| setup.add([alt.clone()]), cx).unwrap();
        AccountsStore::save_account(Some(&alt), draft("Alt-One"), cx).unwrap();
        AccountsStore::remove_account(&main, cx).unwrap();
    });
    cx.run_until_parked();
    let saved = Accounts::open(&path).unwrap();
    let setups = saved.setups().list().iter();
    let members: Vec<_> = setups.map(|setup| &setup.members).collect();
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
        AccountsStore::save_setup(None, "Daily", |setup| setup.add([alt.clone()]), cx).unwrap();
        AccountsStore::save_account(Some(&alt), draft("alt2"), cx).unwrap();
    });
    cx.quit();
    let saved = Accounts::open(&path).unwrap();
    assert_eq!(saved.setups().list()[0].members, [AccountId::of("alt2")]);
}

#[test]
fn accounts_and_setups_are_saved_as_version_3_and_read_back() {
    let main = Account {
        custom_name: Some("Main".into()),
        username: "main".into(),
        password: "secret".into(),
        server: None,
    };
    let members = vec![main.id(), AccountId::of("alt2")];
    let step = setups::Step {
        script: "/path/hunt.ts".into(),
        preset: Some(uuid::Uuid::from_u128(7)),
    };
    let mut farm = Setup::new("Farm".into(), members, vec![step]).with_id(SetupId::numbered(1));
    farm.launch = setups::Launch {
        new_window: true,
        grid: true,
    };
    let accounts = Accounts::new(vec![main], Setups::parse(vec![farm]).unwrap());
    let encoded = accounts.encode().unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&encoded).unwrap(),
        serde_json::json!({
            "version": 3,
            "accounts": [{ "name": "Main", "username": "main", "password": "secret" }],
            "setups": [{
                "id": "00000000-0000-4000-8000-000000000001",
                "name": "Farm",
                "members": ["main", "alt2"],
                "queue": [{
                    "script": "/path/hunt.ts",
                    "preset": "00000000-0000-0000-0000-000000000007",
                }],
                "launch": { "newWindow": true, "grid": true },
            }],
        })
    );
    let reopened = Accounts::parse(&encoded).unwrap();
    assert_eq!(reopened.list(), accounts.list());
    assert_eq!(reopened.setups(), accounts.setups());
    let empty: serde_json::Value =
        serde_json::from_slice(&Accounts::default().encode().unwrap()).unwrap();
    assert_eq!(
        empty,
        serde_json::json!({ "version": 3, "accounts": [], "setups": [] })
    );
}

#[test]
fn a_file_is_read_only_in_a_format_this_mira_knows() {
    let parse = |file: serde_json::Value| Accounts::parse(file.to_string().as_bytes());
    let setup = |id: SetupId, name: &str| Setup::new(name.into(), vec![], vec![]).with_id(id);
    let (farm, bosses) = (SetupId::numbered(1), SetupId::numbered(2));
    let with_setups = |second: SetupId| {
        serde_json::json!({
            "version": 2,
            "accounts": [],
            "setups": [setup(farm, "Farm"), setup(second, "Bosses")],
        })
    };
    assert_eq!(parse(with_setups(bosses)).unwrap().setups().list().len(), 2);
    assert_eq!(
        parse(with_setups(farm)).err(),
        Some(Unparsed::Damaged(
            "Bosses has the same id as another setup".into()
        ))
    );
    for damaged in [
        serde_json::json!({ "version": 2, "accounts": [], "setups": [], "other": 1 }),
        serde_json::json!({ "version": 2, "accounts": [{"name":"Main","username":"main"}], "setups": [] }),
    ] {
        assert!(
            matches!(parse(damaged.clone()), Err(Unparsed::Damaged(_))),
            "{damaged}"
        );
    }
    for refused in [
        serde_json::json!({ "version": 4, "people": [] }),
        serde_json::json!({ "version": 1, "accounts": [], "setups": [] }),
        serde_json::json!({ "accounts": [] }),
        serde_json::json!({ "accounts": [], "setups": [] }),
    ] {
        assert!(
            matches!(parse(refused.clone()), Err(Unparsed::Unsupported(_))),
            "{refused}"
        );
    }
}

#[gpui::test]
fn setup_members_follow_the_account_list(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    let account = |name| serde_json::json!({ "name": name, "username": name, "password": "p" });
    let ids = |names: &[&str]| -> Vec<_> { names.iter().map(|name| AccountId::of(name)).collect() };
    let dailies = SetupId::numbered(1);
    fs::write(
        &path,
        serde_json::json!({
            "version": 2,
            "accounts": (["main", "alt1", "alt2"].map(account)),
            "setups": [{
                "id": dailies,
                "name": "Dailies",
                "members": ["removed", "alt2", "Main"],
                "queue": [],
            }],
        })
        .to_string(),
    )
    .unwrap();
    let bosses = cx.update(|cx| {
        install(&path, cx);
        let members = |id, cx: &App| AccountsStore::read(cx).setup(id).unwrap().members.clone();
        assert_eq!(members(dailies, cx), ids(&["main", "alt2", "removed"]));
        AccountsStore::edit_setup(dailies, |setup| setup.add(ids(&["alt1"])), cx).unwrap();
        assert_eq!(
            members(dailies, cx),
            ids(&["main", "alt1", "alt2", "removed"])
        );
        let both = ids(&["alt2", "main"]);
        let (bosses, _) =
            AccountsStore::save_setup(None, "Bosses", |setup| setup.members = both, cx).unwrap();
        assert_eq!(members(bosses, cx), ids(&["main", "alt2"]));
        bosses
    });
    cx.run_until_parked();
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        saved["setups"][0]["members"],
        serde_json::json!(["main", "alt1", "alt2", "removed"])
    );
    assert_eq!(saved["setups"][1]["id"], serde_json::json!(bosses));
    assert_eq!(
        saved["setups"][1]["members"],
        serde_json::json!(["main", "alt2"])
    );
}

#[test]
fn a_file_that_cant_be_read_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    fs::write(&path, "{ not json").unwrap();
    assert_eq!(
        Accounts::open(&path).err().unwrap(),
        "accounts.json is damaged. Restore it from a backup, then try again."
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    for file in [
        r#"{ "accounts": [], "setups": [{ "id": 1, "name": "Daily", "members": [] }] }"#,
        r#"{ "version": 4, "accounts": [] }"#,
    ] {
        fs::write(&path, file).unwrap();
        assert_eq!(
            Accounts::open(&path).err().unwrap(),
            "Mira can't read this accounts.json format. Restore a backup saved by this version of Mira."
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), file);
    }
}
