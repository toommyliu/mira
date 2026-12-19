use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window, actions};
use mira_ui::primitives::text_field;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionVersion, NSApplication,
};
use objc2_foundation::{NSDictionary, NSString, ns_string};

use crate::{
    quit::Quit,
    ruffle_view::{self as game, OpenTool, Tool},
};

actions!(
    mira,
    [
        About,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        ToggleFullScreen
    ]
);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]);
    cx.on_action(|_: &About, _| show_about());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Minimize, cx| in_active_window(cx, Window::minimize_window));
    cx.on_action(|_: &Zoom, cx| in_active_window(cx, Window::zoom_window));
    cx.on_action(|_: &ToggleFullScreen, cx| in_active_window(cx, Window::toggle_fullscreen));
}

fn show_about() {
    let Some(main) = objc2::MainThreadMarker::new() else {
        return;
    };
    let version = NSString::from_str(&crate::updates::about_version());
    let keys = unsafe {
        [
            NSAboutPanelOptionApplicationVersion,
            NSAboutPanelOptionVersion,
        ]
    };
    // An empty build version stops AppKit from appending CFBundleVersion, the workflow run number.
    let values: [&AnyObject; 2] = [&version, ns_string!("")];
    let options = NSDictionary::from_slices(&keys, &values);
    unsafe {
        NSApplication::sharedApplication(main).orderFrontStandardAboutPanelWithOptions(&options)
    };
}

fn in_active_window(cx: &mut App, act: fn(&Window)) {
    if let Some(window) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| act(window));
        });
    }
}

pub(crate) fn set_menus(cx: &mut App) {
    let menus = menus(cx);
    cx.set_menus(menus);
}

fn menus(cx: &App) -> Vec<Menu> {
    vec![
        Menu::new("Mira").items([
            MenuItem::action("About Mira", About),
            MenuItem::action("Check for Updates…", crate::updates::CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", game::settings::OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Mira", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Mira", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Close Window", game::CloseSession)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", text_field::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", text_field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", text_field::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", text_field::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", text_field::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", text_field::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find", text_field::Find),
        ]),
        Menu::new("View").items([
            game::settings::appearance_menu(cx),
            MenuItem::separator(),
            MenuItem::action("Sidebar", game::ToggleSidebar),
            MenuItem::action("Grid View", game::ToggleGrid),
            MenuItem::separator(),
            MenuItem::action("Client", game::OpenClient),
            MenuItem::action("Manager", game::OpenManager),
            MenuItem::action("Combat profiles", game::OpenCombatProfiles),
            MenuItem::separator(),
            MenuItem::action("Scripts", OpenTool(Tool::Scripts)),
            MenuItem::action("Environment", OpenTool(Tool::Environment)),
            MenuItem::action("Loader/Grabber", OpenTool(Tool::LoaderGrabber)),
            MenuItem::action("Packets", OpenTool(Tool::Packets)),
            MenuItem::separator(),
            MenuItem::action("Toggle Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use gpui::MenuItem;

    use crate::{settings, shortcuts};

    #[gpui::test]
    fn settings_and_keyboard_layout_changes_rebuild_the_right_bindings_and_menus(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            ruffle_view::OpenBank,
            settings::{Overrides, Shortcut, theme::Appearance},
        };
        let dir = crate::test_support::scratch("menu-changes");
        cx.update(|cx| {
            settings::load(dir.join("settings.json"), crate::settings_changed, cx);
            let has_menus = |cx: &gpui::App| cx.get_menus().is_some_and(|menus| !menus.is_empty());
            let bank = |cx: &gpui::App| shortcuts::keys_for(&OpenBank, cx);
            settings::set_confirm_close(false, cx);
            settings::set_pointer_cursors(true, cx);
            assert!(!has_menus(cx));
            assert_eq!(bank(cx), None);
            settings::set_appearance(Appearance::Dark, cx);
            assert!(has_menus(cx));
            assert_eq!(bank(cx), None);
            cx.set_menus([]);
            settings::set_shortcuts(
                Overrides::from([(Shortcut::Bank, Some("cmd-k".into()))]),
                cx,
            );
            assert!(has_menus(cx));
            assert_eq!(bank(cx).as_deref(), Some("⌘K"));
            cx.set_menus([]);
            cx.key_bindings().borrow_mut().clear();
            crate::keyboard_layout_changed(cx);
            assert!(has_menus(cx));
            assert_eq!(bank(cx).as_deref(), Some("⌘K"));
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn the_view_menu_lists_each_window_with_its_saved_shortcut(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!("mira-view-menu-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"shortcuts":{"manager":"ctrl-alt-m","combatProfiles":"ctrl-alt-c","scripts":"ctrl-alt-s","environment":"ctrl-alt-e","loaderGrabber":"ctrl-alt-l","packets":"ctrl-alt-p"}}"#,
        )
        .unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            settings::init(path.clone(), cx);
            shortcuts::apply(cx);
            let view = super::menus(cx)
                .into_iter()
                .find(|menu| menu.name == "View")
                .unwrap();
            let items: Vec<String> = view
                .items
                .iter()
                .map(|item| match item {
                    MenuItem::Action { name, action, .. } => {
                        match shortcuts::keys_for(action.as_ref(), cx) {
                            Some(keys) => format!("{name} {keys}"),
                            None => name.to_string(),
                        }
                    }
                    MenuItem::Submenu(menu) => format!("{} >", menu.name),
                    MenuItem::Separator | MenuItem::SystemMenu(_) => "-".into(),
                })
                .collect();
            assert_eq!(
                items,
                [
                    "Appearance >",
                    "-",
                    "Sidebar ⌃⌘S",
                    "Grid View ⌃⌘G",
                    "-",
                    "Client",
                    "Manager ⌃⌥M",
                    "Combat profiles ⌃⌥C",
                    "-",
                    "Scripts ⌃⌥S",
                    "Environment ⌃⌥E",
                    "Loader/Grabber ⌃⌥L",
                    "Packets ⌃⌥P",
                    "-",
                    "Toggle Full Screen",
                ]
            );
        });
        std::fs::remove_file(path).unwrap();
    }
}
