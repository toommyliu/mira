use super::{
    tests::{dialogs, open_host},
    *,
};
use crate::packages::SkuaFixture;
use gpui::{TestAppContext, VisualTestContext};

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
    fixture.init(cx);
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
            press(cx, "tab tab enter");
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
    press(cx, "tab tab enter");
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

fn start_collection(dialogs: &Entity<PackageDialogs>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        dialogs.update(cx, |dialogs, cx| {
            dialogs.begin_install(Locator::parse("auqw/Scripts", "").unwrap(), window, cx)
        });
        window.draw(cx).clear(cx);
    });
}

fn escape_before_delivery(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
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
fn failed_installs_return_focus_to_the_link_for_retry(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (dialogs, cx) = open(&fixture, cx);
    cx.simulate_input("github.com/auqw/Scripts");
    press(cx, "enter");
    cx.update(|window, cx| {
        let install = dialogs.read(cx).install.as_ref().unwrap();
        assert!(install.error.is_some());
        assert!(install.link.focus_handle(cx).is_focused(window));
    });
    fixture.scripts();
    press(cx, "enter");
    assert!(cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts().is_dir()));
}

#[gpui::test]
fn another_enter_during_install_leaves_the_download_running(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (_dialogs, cx) = open(&fixture, cx);
    press(cx, "tab tab");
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
fn escape_cancels_a_pending_download(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    let (dialogs, cx) = open(&fixture, cx);
    start_collection(&dialogs, cx);
    escape_before_delivery(cx);
    cx.run_until_parked();
    assert!(fixture.requests().is_empty());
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

fn late_escape(cx: &mut TestAppContext, reopen: bool) {
    let fixture = SkuaFixture::new();
    fixture.scripts();
    fixture.init(cx);
    cx.update(mira_ui::init);
    let (dialogs, mut window) = open_host(cx);
    let cx = &mut window;
    cx.run_until_parked();
    cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
    cx.run_until_parked();
    cx.simulate_accessibility_activation();
    let scripts = cx.update(|_, cx| packages::packages(cx).read(cx).skua_scripts());
    let mut events = cx.events::<PackageEvent, _>(&dialogs);
    start_collection(&dialogs, cx);
    while !scripts.join("Example.cs").is_file() {
        assert!(cx.executor().tick());
    }
    escape_before_delivery(cx);
    if reopen {
        escape_before_delivery(cx);
        cx.update(|window, cx| dialogs.update(cx, |dialogs, cx| dialogs.open_install(window, cx)));
    }
    cx.run_until_parked();
    assert!(scripts.join(packages::RECEIPT).is_file());
    assert!(cx.debug_bounds("toast: Installed Skua").is_some());
    if reopen {
        assert_eq!(focused_control(cx)["label"], "GitHub link");
    } else {
        let tree = cx
            .update(|window, _| window.debug_a11y_tree_json())
            .unwrap();
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let notices = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .filter(|node| node["aria"]["label"] == "Installed Skua");
        assert_eq!(notices.count(), 1);
    }
    assert_eq!(fixture.requests().len(), 3);
    assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
    assert!(events.try_recv().is_err());
    dialogs.read_with(cx, |dialogs, _| {
        assert_eq!(dialogs.install.is_some(), reopen);
    });
}

#[gpui::test]
fn escape_after_publication_refreshes_library(cx: &mut TestAppContext) {
    late_escape(cx, false);
}

#[gpui::test]
fn dismissed_publication_leaves_the_next_dialog_open(cx: &mut TestAppContext) {
    late_escape(cx, true);
}

#[gpui::test]
fn dismissing_after_the_package_change_refreshes_the_library_once(cx: &mut TestAppContext) {
    for cancel in [false, true] {
        let fixture = SkuaFixture::new();
        fixture.scripts();
        let (dialogs, cx) = open(&fixture, cx);
        let mut events = cx.events::<PackageEvent, _>(&dialogs);
        let (published, changed) = std::sync::mpsc::channel();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(
                &packages::packages(cx),
                move |_, _: &packages::Changed, _| {
                    published.send(()).unwrap();
                },
            )
        });
        start_collection(&dialogs, cx);
        while changed.try_recv().is_err() {
            assert!(cx.executor().tick());
        }
        if cancel {
            escape_before_delivery(cx);
        } else {
            dialogs.update(cx, |dialogs, cx| dialogs.close_install(false, cx));
        }
        cx.run_until_parked();
        assert!(matches!(events.try_recv(), Ok(PackageEvent::Changed)));
        assert!(events.try_recv().is_err());
    }
}

fn focused_control(cx: &mut VisualTestContext) -> serde_json::Value {
    let tree = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    tree["nodes"][tree["gpui_focus"].as_str().unwrap()]["aria"].clone()
}

#[gpui::test]
fn install_controls_describe_the_source_and_permissions(cx: &mut TestAppContext) {
    let fixture = SkuaFixture::new();
    let (_dialogs, cx) = open(&fixture, cx);
    cx.simulate_resize(gpui::size(px(800.0), px(400.0)));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext, label: &str| {
        let control = focused_control(cx);
        assert_eq!(control["label"], label);
        let detail = control["description"].as_str().unwrap();
        assert!(detail.contains("C# scripts run with your account’s permissions."));
        assert!(detail.contains("auqw"));
    };
    press(cx, "tab tab");
    check(cx, "Install Skua scripts");
    press(cx, "shift-tab shift-tab");
    cx.simulate_input("github.com/auqw/Scripts");
    cx.run_until_parked();
    check(cx, "GitHub link");
    press(cx, "tab");
    check(cx, "Branch");
    press(cx, "tab tab");
    check(cx, "Install Skua scripts");
    press(cx, "shift-tab shift-tab");
    check(cx, "Branch");
    cx.simulate_input("main");
    cx.run_until_parked();
    assert!(focused_control(cx)["description"].is_null());
    press(cx, "shift-tab");
    assert!(focused_control(cx)["description"].is_null());
    assert!(fixture.requests().is_empty());
}

#[test]
fn snapshot_skua_install() {
    dialogs("skua-recommended", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
    });
    dialogs("skua-installing", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        dialogs.installing = Some(Progress::Dialog {
            cancel: tokio::sync::oneshot::channel().0,
            label: "Installing Skua scripts…",
        });
    });
    dialogs("skua-busy", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        let toast = Toaster::push(
            &dialogs.toasts,
            Toast::new("Installing package…").loading(),
            cx,
        );
        dialogs.installing = Some(Progress::Toast(toast));
    });
    dialogs("skua-link", |dialogs, window, cx| {
        dialogs.open_install(window, cx);
        let install = dialogs.install.as_mut().unwrap();
        install.link.update(cx, |input, cx| {
            input.set_text("https://github.com/auqw/Scripts/tree/Skua", cx)
        });
    });
}
