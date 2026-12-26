use super::*;

fn open_setups<'a>(
    name: &str,
    setup: Option<&str>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<Manager>,
    &'a mut gpui::VisualTestContext,
    PathBuf,
) {
    let (manager, cx, dir) = open_manager(name, setup, cx);
    cx.update(|_, cx| supply_catalog(cx));
    cx.simulate_resize(size(px(1000.0), px(600.0)));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (manager, cx, dir)
}

fn choose(item: &str, cx: &mut gpui::VisualTestContext) {
    let steps = ["Edit", "Duplicate", "Delete…"];
    let steps = steps.iter().position(|each| *each == item).unwrap();
    press("Daily actions", cx);
    for _ in 0..steps {
        keystroke("down", cx);
    }
    keystroke("enter", cx);
}

fn page(manager: &gpui::Entity<Manager>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    manager.read_with(cx, |manager, cx| match manager.page.scope() {
        Scope::All => None,
        Scope::Setup(id) => Some(AccountsStore::read(cx).setup(id)?.name.clone()),
    })
}

fn names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let setups = AccountsStore::read(cx).setups();
        setups.iter().map(|setup| setup.name.clone()).collect()
    })
}

#[gpui::test]
fn a_setups_menu_edits_it_and_gives_focus_back(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_setups("setup-menu-edit", Some("Daily"), cx);
    choose("Edit", cx);
    let name = manager.read_with(cx, |manager, cx| {
        let form = manager.setup_form.as_ref().filter(|form| form.open);
        form.map(|form| form.name.read(cx).text().to_owned())
    });
    assert_eq!(name.as_deref(), Some("Daily"));
    keystroke("escape", cx);
    assert_eq!(focused(cx), "Daily actions");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setups_menu_asks_before_deleting_it(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_setups("setup-menu-delete", Some("Daily"), cx);
    choose("Delete…", cx);
    press("Cancel", cx);
    assert_eq!(focused(cx), "Daily actions");
    assert_eq!(names(cx), ["Daily", "Warlord farm"]);
    choose("Delete…", cx);
    press("Delete setup", cx);
    assert_eq!(names(cx), ["Warlord farm"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn duplicating_a_setup_opens_a_copy_without_its_schedule(cx: &mut gpui::TestAppContext) {
    use crate::schedules::{self, ScheduleTrigger};
    let (manager, cx, dir) = open_setups("setup-menu-duplicate", Some("Daily"), cx);
    let daily = cx.update(|_, cx| {
        let daily = id_of("Daily", cx);
        let trigger = ScheduleTrigger::every_day(schedules::default_start(cx));
        schedules::save(daily, trigger, cx).unwrap();
        daily
    });
    cx.run_until_parked();
    choose("Duplicate", cx);
    assert_eq!(page(&manager, cx).as_deref(), Some("Daily copy"));
    cx.read(|cx| {
        let (original, copy) = (setup_named("Daily", cx), setup_named("Daily copy", cx));
        assert_eq!(copy.members, original.members);
        assert_eq!(copy.queue, original.queue);
        assert!(schedules::planned(daily, cx).is_some());
        assert!(schedules::planned(copy.id(), cx).is_none());
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn going_somewhere_else_before_the_copy_is_saved_stays_there(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_setups("setup-menu-moved-on", Some("Daily"), cx);
    manager.update(cx, |manager, cx| {
        manager.duplicate_setup(id_of("Daily", cx), cx);
        manager.open_scope(Scope::Setup(id_of("Warlord farm", cx)), cx);
    });
    cx.run_until_parked();
    assert_eq!(names(cx), ["Daily", "Warlord farm", "Daily copy"]);
    assert_eq!(page(&manager, cx).as_deref(), Some("Warlord farm"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_setup_that_cannot_be_duplicated_says_why_and_stays_put(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_setups("setup-menu-refused", Some("Daily"), cx);
    let blocked = block_replacement(dir.join("accounts.json"));
    choose("Duplicate", cx);
    let failed = notice(&manager, cx).expect("the locked file cannot be replaced");
    assert!(
        failed.starts_with("Mira couldn't save the accounts and setups"),
        "{failed}"
    );
    assert_eq!(page(&manager, cx).as_deref(), Some("Daily"));
    assert_eq!(names(cx), ["Daily", "Warlord farm"]);
    drop(blocked);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn tab_goes_from_a_setups_menu_on_into_its_page(cx: &mut gpui::TestAppContext) {
    let (_, cx, dir) = open_setups("setup-menu-tab", Some("Daily"), cx);
    tab_to("Daily actions", cx);
    for _ in 0..8 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        if focused(cx) == "Edit" {
            break;
        }
    }
    assert_eq!(focused(cx), "Edit");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn an_unfinished_setup_offers_what_it_still_needs(cx: &mut gpui::TestAppContext) {
    let (manager, cx, dir) = open_setups("setup-unfinished", Some("Daily"), cx);
    let shows = |label: &str, cx: &mut gpui::VisualTestContext| {
        accessibility_tree(cx)
            .to_string()
            .contains(&format!("\"{label}\""))
    };
    assert!(shows("Add schedule", cx));
    for (clear, needs) in [
        (
            (|setup| setup.members.clear()) as fn(&mut Setup),
            "Add accounts",
        ),
        (|setup| setup.queue.clear(), "Add scripts and accounts"),
    ] {
        cx.update(|_, cx| change_setup(id_of("Daily", cx), cx, clear));
        cx.run_until_parked();
        assert!(!shows("Add schedule", cx));
        press(needs, cx);
        assert!(manager.read_with(cx, |manager, _| {
            manager.setup_form.as_ref().is_some_and(|form| form.open)
        }));
        keystroke("escape", cx);
        assert_eq!(focused(cx), needs);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
