use super::{
    tests::{dialogs, open_host},
    *,
};
use crate::packages::SkuaFixture;
use gpui::{Focusable as _, TestAppContext, VisualTestContext};

fn press(cx: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        cx.simulate_keystrokes(key);
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        cx.run_until_parked();
    }
}

fn open<'a>(
    fixture: &SkuaFixture,
    cx: &'a mut TestAppContext,
) -> (Entity<PackageDialogs>, &'a mut VisualTestContext) {
    fixture.init(crate::script_inputs::PACKAGE_HOOKS, cx);
    cx.update(mira_ui::init);
    let (dialogs, cx) =
        cx.add_window_view(|window, cx| PackageDialogs::new(Toaster::new(window, cx), cx));
    cx.run_until_parked();
    cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let input = &dialogs.read(cx).install.as_ref().unwrap().link;
        assert!(input.focus_handle(cx).is_focused(window));
    });
    assert!(fixture.requests().is_empty());
    (dialogs, cx)
}

#[gpui::test]
fn the_recommendation_and_pasted_links_install_only_the_collection(cx: &mut TestAppContext) {
    for link in [
        None,
        Some("github.com/AUQW/scripts"),
        Some("https://github.com/auqw/Scripts/tree/Skua"),
    ] {
        let fixture = SkuaFixture::new();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        let mut events = cx.events::<PackageEvent, _>(&dialogs);
        if let Some(link) = link {
            cx.simulate_input(link);
            press(cx, "enter");
        } else {
            press(cx, "tab enter");
        }
        let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
        assert!(scripts.join("Example.cs").is_file());
        assert_eq!(
            fixture.requests(),
            [
                "/repos/auqw/Scripts",
                "/repos/auqw/Scripts/branches/Skua",
                "/repos/auqw/Scripts/zipball/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ]
        );
        assert!(matches!(events.try_recv(), Ok(PackageEvent::Installed(root)) if root == scripts));
        assert!(events.try_recv().is_err());
    }
}

#[gpui::test]
fn updating_and_removing_the_collection_each_refresh_the_library_once(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, cx) = open(&fixture, cx);
    press(cx, "tab enter");
    let root = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
    fixture.newer_scripts();
    let mut events = cx.events::<PackageEvent, _>(&dialogs);
    dialogs.update(cx, |dialogs, cx| {
        dialogs.update(root.clone(), "Skua".into(), false, cx)
    });
    cx.run_until_parked();
    let receipt = packages::Receipt::read(&root).unwrap().unwrap();
    assert_eq!(receipt.commit.as_str(), "b".repeat(40));
    assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
    assert!(events.try_recv().is_err());
    assert_eq!(
        &fixture.requests()[3..],
        [
            "/repositories/42",
            "/repos/auqw/Scripts/branches/Skua",
            "/repos/auqw/Scripts/zipball/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ]
    );

    dialogs.update(cx, |dialogs, cx| {
        dialogs.open_uninstall(root.clone(), "Skua".into(), cx)
    });
    cx.run_until_parked();
    assert!(root.exists());
    press(cx, "tab enter");
    assert!(!root.exists());
    assert_eq!(fixture.requests().len(), 6);
    assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
    assert!(events.try_recv().is_err());
}

fn open_hosted(
    fixture: &SkuaFixture,
    cx: &mut TestAppContext,
) -> (Entity<PackageDialogs>, VisualTestContext) {
    fixture.init(crate::script_inputs::PACKAGE_HOOKS, cx);
    cx.update(mira_ui::init);
    let (dialogs, mut window) = open_host(cx);
    window.update(|window, cx| {
        window.activate_window();
        dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx));
    });
    window.run_until_parked();
    (dialogs, window)
}

fn start_collection(dialogs: &Entity<PackageDialogs>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        dialogs.update(cx, |dialogs, cx| {
            dialogs.begin_install(Locator::parse("auqw/Scripts").unwrap(), None, cx)
        });
        window.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn submitting_during_a_package_check_keeps_the_link_for_retry(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, cx) = open(&fixture, cx);
    cx.simulate_input("github.com/auqw/Scripts");
    cx.update(|window, cx| {
        let check = packages::packages(cx).update(cx, |state, cx| state.check(true, cx));
        window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
        check.detach();
    });
    cx.run_until_parked();
    assert!(fixture.requests().is_empty());
    dialogs.read_with(cx, |dialogs, _| {
        assert_eq!(
            dialogs.install.as_ref().unwrap().error.as_deref(),
            Some("Wait for the current package action to finish.")
        );
    });
    press(cx, "enter");
    assert_eq!(fixture.requests().len(), 3);
}

#[gpui::test]
fn retrying_a_typed_link_reopens_it_with_the_error(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (dialogs, mut window) = open_hosted(&fixture, cx);
    let cx = &mut window;
    cx.simulate_input("github.com/auqw/Scripts");
    press(cx, "enter");
    assert!(dialogs.read_with(cx, |dialogs, _| dialogs.install.is_none()));
    assert!(cx.debug_bounds("toast: Couldn't install package").is_some());
    press(cx, "f6 tab enter");
    cx.update(|window, cx| {
        let install = dialogs.read(cx).install.as_ref().unwrap();
        assert_eq!(install.link.read(cx).text(), "github.com/auqw/Scripts");
        assert!(install.error.is_some());
        assert!(install.link.focus_handle(cx).is_focused(window));
    });
    fixture.scripts();
    press(cx, "enter");
    assert!(cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts().is_dir()));
    assert!(cx.debug_bounds("toast: Installed Skua").is_some());
}

#[gpui::test]
fn retrying_a_recommendation_installs_it_again(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (dialogs, mut window) = open_hosted(&fixture, cx);
    let cx = &mut window;
    press(cx, "tab enter");
    assert!(cx.debug_bounds("toast: Couldn't install package").is_some());
    fixture.scripts();
    press(cx, "f6 tab enter");
    assert!(dialogs.read_with(cx, |dialogs, _| dialogs.install.is_none()));
    assert!(cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts().is_dir()));
    assert!(cx.debug_bounds("toast: Installed Skua").is_some());
}

#[gpui::test]
fn another_enter_during_install_leaves_the_download_running(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (_dialogs, cx) = open(&fixture, cx);
    press(cx, "tab");
    cx.update(|window, cx| {
        let enter = gpui::Keystroke::parse("enter").unwrap();
        for _ in 0..2 {
            window.dispatch_keystroke(enter.clone(), cx);
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: enter.clone(),
                }),
                cx,
            );
            window.draw(cx).clear(cx);
        }
    });
    cx.run_until_parked();
    assert!(cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts().is_dir()));
}

#[gpui::test]
fn cancelling_from_the_toast_stops_a_pending_download(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, mut window) = open_hosted(&fixture, cx);
    let cx = &mut window;
    start_collection(&dialogs, cx);
    cx.update(|window, cx| {
        for key in ["f6", "tab", "enter"] {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
            window.draw(cx).clear(cx);
        }
    });
    cx.run_until_parked();
    assert!(fixture.requests().is_empty());
    assert!(cx.debug_bounds("toast: Installation cancelled").is_some());
    cx.update(|_, cx| {
        let state = packages::packages(cx).read(cx);
        assert!(state.activity().is_none());
        assert!(!state.skua_scripts().exists());
    });
}

#[gpui::test]
fn reopening_during_install_reports_one_install_without_selecting_it(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, window) = open(&fixture, cx);
    let scripts = window.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
    start_collection(&dialogs, window);
    window.update(|window, _| window.remove_window());
    drop(dialogs);
    let (reopened, mut window) = open_host(cx);
    let mut events = cx.events::<PackageEvent, _>(&reopened);
    cx.run_until_parked();
    assert!(scripts.join(packages::RECEIPT).is_file());
    assert_eq!(fixture.requests().len(), 3);
    assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
    assert!(events.try_recv().is_err());
    assert!(window.debug_bounds("toast: Installed Skua").is_some());
    assert!(cx.read(|cx| packages::packages(cx).read(cx).activity().is_none()));
}

#[gpui::test]
fn closing_after_publication_reports_success_on_next_open_only(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, window) = open(&fixture, cx);
    let scripts = window.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
    start_collection(&dialogs, window);
    while !scripts.join("Example.cs").is_file() {
        assert!(window.executor().tick());
    }
    window.update(|window, _| window.remove_window());
    drop(dialogs);
    cx.run_until_parked();
    assert!(cx.read(|cx| packages::packages(cx).read(cx).activity().is_none()));
    let (reopened, mut window) = open_host(cx);
    let mut events = cx.events::<PackageEvent, _>(&reopened);
    cx.run_until_parked();
    assert!(window.debug_bounds("toast: Installed Skua").is_some());
    assert!(events.try_recv().is_err());
    window.update(|window, _| window.remove_window());
    drop(reopened);
    let (_, mut window) = open_host(cx);
    cx.run_until_parked();
    assert!(window.debug_bounds("toast: Installed Skua").is_none());
}

#[gpui::test]
fn background_install_reports_script_errors_on_reopen(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (dialogs, window) = open(&fixture, cx);
    start_collection(&dialogs, window);
    window.update(|window, _| window.remove_window());
    drop(dialogs);
    cx.run_until_parked();
    let (_, mut window) = open_host(cx);
    cx.run_until_parked();
    assert!(
        window
            .debug_bounds("toast: Couldn't install package")
            .is_some()
    );
}

fn focused_control(cx: &mut VisualTestContext) -> serde_json::Value {
    let tree = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    tree["nodes"][tree["gpui_focus"].as_str().unwrap()]["aria"].clone()
}

#[gpui::test]
fn install_controls_describe_the_source(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (_dialogs, cx) = open(&fixture, cx);
    cx.simulate_resize(gpui::size(px(800.0), px(400.0)));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let check_for = |cx: &mut VisualTestContext, label: &str, description: &str| {
        let control = focused_control(cx);
        assert_eq!(control["label"], label);
        assert_eq!(control["description"], description);
    };
    let check = |cx: &mut VisualTestContext, label: &str| {
        check_for(cx, label, "Skua scripts from auqw/Scripts.")
    };
    press(cx, "tab");
    check(cx, "Install");
    press(cx, "shift-tab");
    cx.simulate_input("github.com/auqw/Scripts");
    cx.run_until_parked();
    check(cx, "GitHub link");
    press(cx, "tab tab");
    check(cx, "Install");
    press(cx, "shift-tab shift-tab cmd-a");
    cx.simulate_input("github.com/l0newolf12/UltrasLW");
    cx.run_until_parked();
    let ultras = "Army scripts for ultra bosses and dungeons from l0newolf12/UltrasLW.";
    check_for(cx, "GitHub link", ultras);
    press(cx, "tab tab");
    check_for(cx, "Install", ultras);
    press(cx, "shift-tab shift-tab cmd-a");
    cx.simulate_input("github.com/auqw/Scripts/tree/main");
    cx.run_until_parked();
    assert_eq!(focused_control(cx)["label"], "GitHub link");
    assert!(focused_control(cx)["description"].is_null());
    assert!(fixture.requests().is_empty());
}

#[test]
fn snapshot_skua_install() {
    dialogs("skua-recommended", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
    });
    dialogs("skua-busy", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        let toast = Toaster::push(
            &dialogs.toasts,
            Toast::new("Installing package…").loading(),
            cx,
        );
        dialogs.installing = Some(Installing {
            toast,
            cancel: None,
        });
    });
    dialogs("skua-link", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        let install = dialogs.install.as_mut().unwrap();
        install.link.update(cx, |input, cx| {
            input.set_text("https://github.com/auqw/Scripts/tree/Skua", cx)
        });
    });
    dialogs("ultras-link", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        let install = dialogs.install.as_mut().unwrap();
        install.link.update(cx, |input, cx| {
            input.set_text("https://github.com/l0newolf12/UltrasLW", cx)
        });
    });
}
