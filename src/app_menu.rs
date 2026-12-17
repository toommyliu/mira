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
    settings,
    updates::preview,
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
    let preview = preview::running().is_some();
    let name = if preview { "Mira Preview" } else { "Mira" };
    let mut app = vec![MenuItem::action(format!("About {name}"), About)];
    if !preview {
        app.push(MenuItem::action(
            "Check for Updates…",
            crate::updates::CheckForUpdates,
        ));
    }
    app.extend([
        MenuItem::separator(),
        MenuItem::action("Settings…", settings::OpenSettings),
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {name}"), Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action(format!("Quit {name}"), Quit),
    ]);
    vec![
        Menu::new(name).items(app),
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
            settings::appearance_menu(cx),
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
        Menu::new("Help").items([MenuItem::action(
            if preview {
                "Share Preview Feedback…"
            } else {
                "Try a Fix…"
            },
            preview::TryFix,
        )]),
    ]
}

#[cfg(test)]
mod tests {
    use gpui::MenuItem;

    use crate::{settings, shortcuts};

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
            settings::init(path.clone(), |_| {}, cx);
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
