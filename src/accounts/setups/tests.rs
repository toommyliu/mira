use super::*;
use crate::accounts::install_from;

const FARM: SetupId = SetupId::numbered(1);
const BOSSES: SetupId = SetupId::numbered(2);

fn account(username: &str) -> AccountId {
    AccountId::of(username)
}

fn setup(id: SetupId, name: &str, members: &[&str]) -> Setup {
    let members = members.iter().map(|username| account(username)).collect();
    Setup::new(name.into(), members, vec![Step::of("/scripts/daily.ts")]).with_id(id)
}

#[test]
fn a_saved_file_reads_back_as_it_was_written() {
    let preset = Uuid::from_u128(7);
    let mut farm = setup(FARM, "Farm", &["main", "alt"]);
    farm.queue.push(Step {
        script: "/scripts/daily.ts".into(),
        preset: Some(preset),
    });
    farm.launch.grid = true;
    let empty = Setup::new("Empty".into(), Vec::new(), Vec::new()).with_id(BOSSES);
    let setups = Setups(vec![farm, empty]);
    let written: serde_json::Value = serde_json::from_slice(&setups.encode().unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({
            "version": 1,
            "setups": [
                {
                    "id": "00000000-0000-4000-8000-000000000001",
                    "name": "Farm",
                    "members": ["main", "alt"],
                    "queue": [
                        { "script": "/scripts/daily.ts" },
                        { "script": "/scripts/daily.ts", "preset": preset },
                    ],
                    "launch": { "grid": true },
                },
                {
                    "id": "00000000-0000-4000-8000-000000000002",
                    "name": "Empty",
                    "members": [],
                    "queue": [],
                },
            ],
        })
    );
    assert_eq!(Setups::parse(&setups.encode().unwrap()), Ok(setups));
}

#[test]
fn a_file_with_an_unknown_version_or_a_repeated_id_is_refused() {
    let file = |version: u32, second: SetupId| {
        serde_json::json!({
            "version": version,
            "setups": [setup(FARM, "Farm", &[]), setup(second, "Bosses", &[])],
        })
        .to_string()
    };
    assert!(Setups::parse(file(1, BOSSES).as_bytes()).is_ok());
    assert_eq!(
        Setups::parse(file(2, BOSSES).as_bytes()).unwrap_err(),
        "its version is 2, and this Mira reads version 1"
    );
    assert_eq!(
        Setups::parse(file(1, FARM).as_bytes()).unwrap_err(),
        "Bosses has the same id as another setup"
    );
}

#[test]
fn an_account_is_a_member_once_whatever_the_case_of_its_username() {
    let file = serde_json::json!({
        "version": 1,
        "setups": [{ "id": FARM, "name": "Farm", "members": ["Main", "main", "alt"], "queue": [] }],
    });
    let mut setups = Setups::parse(file.to_string().as_bytes()).unwrap();
    setups.edit(FARM, |farm| farm.add([account("MAIN"), account("third")]));
    let farm = setups.get(FARM).unwrap();
    assert_eq!(
        farm.members,
        [account("main"), account("alt"), account("third")]
    );
    let mut farm = farm.clone();
    farm.rename_member(&account("alt"), &account("main"));
    farm.rename_member(&account("third"), &account("fourth"));
    assert_eq!(farm.members, [account("main"), account("fourth")]);
    farm.remove(&account("main"));
    assert_eq!(farm.members, [account("fourth")]);
}

#[test]
fn a_setup_uses_the_preset_of_any_step() {
    let (daily, weekly) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let mut farm = setup(FARM, "Farm", &[]);
    assert!(!farm.uses(daily));
    farm.queue.push(Step {
        script: "/scripts/weekly.ts".into(),
        preset: Some(daily),
    });
    assert!(farm.uses(daily) && !farm.uses(weekly));
}

#[test]
fn a_renamed_setup_needs_a_name_no_other_setup_has() {
    let mut setups = Setups(vec![
        setup(FARM, "Farm", &["main"]),
        setup(BOSSES, "Bosses", &[]),
    ]);
    let before = setups.clone();
    assert_eq!(setups.rename(FARM, "  "), Err(Invalid::NoName));
    assert_eq!(
        setups.rename(BOSSES, "FARM").unwrap_err().to_string(),
        "Another setup is already called FARM."
    );
    assert_eq!(setups, before);
    assert!(setups.rename(BOSSES, "bosses").is_ok());
    setups.rename(FARM, " Daily quests ").unwrap();
    assert_eq!(
        setups.names().collect::<Vec<_>>(),
        ["Daily quests", "bosses"]
    );
}

#[test]
fn a_new_name_takes_the_next_free_number() {
    let taken = ["New setup", "Farm copy"].into_iter();
    assert_eq!(unused_name("New setup", taken.clone()), "New setup 2");
    assert_eq!(unused_name("Farm COPY", taken.clone()), "Farm COPY 2");
    assert_eq!(unused_name("Bosses copy", taken), "Bosses copy");
}

#[test]
fn an_edit_that_swaps_in_another_setup_keeps_the_id_of_the_one_edited() {
    let mut setups = Setups(vec![
        setup(FARM, "Farm", &["main"]),
        setup(BOSSES, "Bosses", &[]),
    ]);
    let farm = setups.get(FARM).unwrap().clone();
    setups.edit(BOSSES, |setup| *setup = farm);
    assert_eq!(setups.get(BOSSES).unwrap().members, [account("main")]);
    assert_eq!(setups.list()[0].id(), FARM);
}

#[gpui::test]
fn setups_are_created_renamed_edited_duplicated_and_removed(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (second, copy) = cx.update(|cx| {
        install_from(dir.path(), cx);
        let dailies = SetupsStore::create_setup(vec![], vec![], cx).unwrap();
        let second = SetupsStore::create_setup(vec![], vec![], cx).unwrap();
        let name = |id, cx: &App| SetupsStore::read(cx).setup(id).unwrap().name.clone();
        assert_eq!(name(dailies, cx), "New setup");
        assert_eq!(name(second, cx), "New setup 2");
        assert!(matches!(
            SetupsStore::rename_setup(dailies, " ", cx),
            Err(SetupError::Invalid(Invalid::NoName))
        ));
        SetupsStore::rename_setup(dailies, " Dailies ", cx).unwrap();
        SetupsStore::edit_setup(
            dailies,
            |setup| {
                setup.add([account("main")]);
                setup.queue = vec![Step::of("/scripts/daily.ts"); 2];
                setup.launch.grid = true;
            },
            cx,
        )
        .unwrap();
        let copy = SetupsStore::duplicate_setup(dailies, cx).unwrap().unwrap();
        SetupsStore::remove_setup(dailies, cx).unwrap();
        assert_eq!(SetupsStore::duplicate_setup(dailies, cx).unwrap(), None);
        (second, copy)
    });
    cx.run_until_parked();
    let reopened = Setups::open(dir.path().join("setups.json")).unwrap();
    let names: Vec<_> = reopened
        .list()
        .iter()
        .map(|setup| (setup.id(), setup.name.as_str()))
        .collect();
    assert_eq!(names, [(second, "New setup 2"), (copy, "Dailies copy")]);
    let copy = reopened.get(copy).unwrap();
    assert_eq!(copy.members, [account("main")]);
    assert_eq!(copy.queue.len(), 2);
    assert!(copy.launch.grid);
}
