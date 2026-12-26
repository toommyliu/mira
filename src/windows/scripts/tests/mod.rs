mod catalog;
mod inputs;
mod packages;
mod queue;
mod selection;
mod snapshots;

use super::*;
use crate::{
    script_inputs::{self, Definition, InputKind},
    windows::script_form::Draft,
};

const INPUTS: &[(&str, &str)] = &[(
    "scripts/inputs.ts",
    include_str!("../../../../examples/inputs.ts"),
)];

const RECEIPT: &str = r#"{"repository":1,"owner":"o","repo":"r","path":"","branch":"main","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{}}"#;

const SKUA_RECEIPT: &str = r#"{"repository":42,"owner":"auqw","repo":"Scripts","path":"","branch":"Skua","commit":"1111111111111111111111111111111111111111","tree":"2222222222222222222222222222222222222222","files":{"CoreBots.cs":"a","scripts.json":"b","Dailies/FreeDailyBoost.cs":"c","s39.cs":"d","s38.cs":"e"}}"#;

fn init_stores(folder: &Path, cx: &mut App) {
    crate::settings::init(folder.join("settings.json"), cx);
    crate::packages::init(
        folder.join("packages"),
        folder.join("skua"),
        folder.join("github-token"),
        cx,
    );
    script_inputs::init(folder.join("inputs.json"), cx);
}

fn scripts_window(
    folder: &Path,
    window: &mut Window,
    cx: &mut Context<ScriptsWindow>,
) -> ScriptsWindow {
    scripts_for_client(scripts_client(folder, cx), folder, window, cx)
}

fn scripts_for_client(
    client: Entity<Client>,
    folder: &Path,
    window: &mut Window,
    cx: &mut Context<ScriptsWindow>,
) -> ScriptsWindow {
    ScriptsWindow::new(
        client,
        folder.join("scripts"),
        folder.join("types"),
        ToolTarget::Selected,
        window,
        cx,
    )
}

fn scripts_client(folder: &Path, cx: &mut App) -> Entity<Client> {
    cx.set_global(ScriptCatalog::new(folder.join("scripts")));
    Client::empty_for_tests(folder, cx)
}

fn form_of(
    scripts: &Entity<ScriptsWindow>,
    script: &Path,
    cx: &mut gpui::VisualTestContext,
) -> Entity<InputsForm> {
    scripts.read_with(cx, |scripts, _| {
        scripts
            .inputs_form(&FormKey::Script(script.to_owned()))
            .cloned()
            .expect("the inputs are loaded")
    })
}

fn pick(scripts: &Entity<ScriptsWindow>, script: &Path, cx: &mut gpui::VisualTestContext) {
    scripts.update(cx, |scripts, cx| {
        scripts.pick(script.to_owned());
        cx.notify();
    });
    cx.run_until_parked();
}

fn insert_options(
    scripts: &Entity<ScriptsWindow>,
    script: &Path,
    options: Arc<SkuaOptions>,
    cx: &mut gpui::VisualTestContext,
) {
    scripts.update(cx, |scripts, cx| {
        scripts.skua_options.insert(script.to_owned(), options);
        cx.notify();
    });
    cx.run_until_parked();
}

fn update_scripts(
    cx: &mut gpui::HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    f: impl Fn(&mut ScriptsWindow, &mut Context<ScriptsWindow>),
) {
    cx.update_window(window, |root, _, cx| {
        let scripts = root
            .downcast::<ScriptsWindow>()
            .expect("the window shows Scripts");
        scripts.update(cx, f);
    })
    .expect("update Scripts");
    cx.run_until_parked();
}

fn pointer(
    position: gpui::Point<Pixels>,
    button: Option<gpui::MouseButton>,
) -> impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle) {
    move |cx, window| {
        let mut events: Vec<gpui::PlatformInput> = [px(0.0), px(1.0)]
            .map(|nudge| {
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: position + gpui::point(nudge, px(0.0)),
                    pressed_button: None,
                    modifiers: Default::default(),
                })
            })
            .into();
        if let Some(button) = button {
            events.push(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                position,
                button,
                click_count: 1,
                first_mouse: false,
                modifiers: Default::default(),
            }));
            events.push(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                position,
                button,
                click_count: 1,
                modifiers: Default::default(),
            }));
        }
        for event in events {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.refresh();
            })
            .expect("send the pointer event");
            cx.run_until_parked();
        }
        cx.advance_clock(Duration::from_secs(1));
    }
}

fn snapshot_client(
    folder: &Path,
    name: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Client> {
    let client = scripts_client(folder, cx);
    if let Some(name) = name {
        let view = cx.new(|cx| {
            let mut view = PlayerView::detached(window, cx);
            view.bar.identified(Some(crate::domain::player::Identity {
                name: name.into(),
                guild: None,
                level: None,
                class: None,
            }));
            view
        });
        client.update(cx, |client, cx| client.hold(view, window, cx));
    }
    client
}

fn snapshot_window_with(
    name: &str,
    size: (f32, f32),
    tab: impl Into<Option<&'static str>>,
    files: &[(&str, &str)],
    setup: fn(&mut ScriptsWindow),
    interact: impl Fn(&mut gpui::HeadlessAppContext, gpui::AnyWindowHandle),
) {
    let tab = tab.into();
    let temp = crate::test_support::scratch("scripts");
    for (file, contents) in files {
        crate::test_support::write(&temp.join(file), contents);
    }
    let size = gpui::size(px(size.0), px(size.1));
    let build = |window: &mut Window, cx: &mut App| {
        init_stores(&temp, cx);
        cx.new(|cx| {
            let client = snapshot_client(&temp, tab, window, cx);
            let mut scripts = scripts_for_client(client, &temp, window, cx);
            setup(&mut scripts);
            scripts
        })
    };
    mira_ui::snapshot_with(name, size, build, |cx, window| {
        update_scripts(cx, window, |scripts, _| {
            assert_eq!(scripts.shown.is_some(), tab.is_some(), "{name}");
        });
        interact(cx, window);
    });
}

struct QueuePage {
    scripts: Entity<ScriptsWindow>,
    entries: Vec<QueuedJob>,
    navigation: QueueNavigation,
}

impl Render for QueuePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let width = window.viewport_size().width - theme.layout.inspector;
        let entries = self.entries.clone();
        let (list, detail) = self.scripts.update(cx, |scripts, cx| {
            for entry in &entries {
                scripts.load_form(Load::Queued(entry), cx);
            }
            (
                scripts.queue_list(&theme, &entries, &self.navigation, width, window, cx),
                scripts.queued_detail(
                    &theme,
                    &entries,
                    self.navigation.index(&entries),
                    window,
                    cx,
                ),
            )
        });
        h_flex()
            .size_full()
            .items_stretch()
            .window_surface(&theme)
            .child(v_flex().flex_1().min_w_0().child(list))
            .child(
                theme
                    .inspector_pane()
                    .p(theme.space(4.0))
                    .children(detail.map(|Detail { heading, body, .. }| {
                        v_flex()
                            .gap(theme.space(4.0))
                            .child(heading)
                            .child(v_flex().gap(theme.space(2.0)).children(body))
                    })),
            )
    }
}

fn skua_field(path: &Path, name: &str, kind: InputKind) -> Arc<SkuaOptions> {
    let described =
        scripting::SkuaDescribed::Inputs(Some(Definition::new(vec![script_inputs::InputField {
            key: name.into(),
            group: None,
            label: name.into(),
            description: None,
            kind,
        }])));
    Arc::new(SkuaOptions {
        entry: path.to_owned(),
        root: SkuaRoot::locate(
            path,
            &path
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("skua/Scripts"),
        ),
        described,
        sources: scripting::SkuaSources::single(path),
    })
}

fn count_options(path: &Path) -> Arc<SkuaOptions> {
    skua_field(
        path,
        "Count",
        InputKind::Number {
            integer: true,
            min: None,
            max: None,
            default: Some(1.0),
        },
    )
}

fn unread_options(path: &Path) -> Arc<SkuaOptions> {
    let mut options = count_options(path);
    Arc::get_mut(&mut options).unwrap().described = scripting::SkuaDescribed::Unread(
        "Inventory unavailable while checking the daily boost reward.".into(),
    );
    options
}

fn open_skua<'a>(
    temp: &Path,
    script: &Path,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<ScriptsWindow>, &'a mut gpui::VisualTestContext) {
    cx.update(mira_ui::init);
    let (scripts, cx) = cx.add_window_view(|window, cx| {
        init_stores(temp, cx);
        let client = scripts_client(temp, cx);
        let tab = cx.new(|cx| PlayerView::detached(window, cx));
        client.update(cx, |client, cx| client.hold(tab, window, cx));
        window.activate_window();
        let mut scripts = scripts_for_client(client, temp, window, cx);
        scripts.pick(script.to_owned());
        scripts
    });
    cx.simulate_resize(gpui::size(px(MIN_WIDTH), px(MIN_HEIGHT)));
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    (scripts, cx)
}

fn skua_fixture<'a>(
    cx: &'a mut gpui::TestAppContext,
    saved: &str,
) -> (
    PathBuf,
    PathBuf,
    Entity<ScriptsWindow>,
    &'a mut gpui::VisualTestContext,
) {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).unwrap();
    let temp = std::env::temp_dir().join(format!("mira-options-{:x}", u64::from_ne_bytes(random)));
    let script = temp.join("scripts/daily.cs");
    fs::create_dir_all(temp.join("scripts")).unwrap();
    fs::write(&script, "// ScriptMain(").unwrap();
    fs::write(temp.join("inputs.json"), saved).unwrap();
    let (scripts, cx) = open_skua(&temp, &script, cx);
    (temp, script, scripts, cx)
}

fn tree(cx: &mut gpui::VisualTestContext) -> serde_json::Value {
    let tree = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .unwrap();
    serde_json::from_str(&tree).unwrap()
}

fn enabled(label: &str, cx: &mut gpui::VisualTestContext) -> bool {
    tree(cx)["nodes"]
        .as_object()
        .unwrap()
        .values()
        .find(|node| node["aria"]["label"] == label)
        .unwrap_or_else(|| panic!("{label} was missing"))["aria"]["on_action"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|action| action == "Click"))
}

fn focused_label(cx: &mut gpui::VisualTestContext) -> Option<String> {
    let tree = tree(cx);
    tree["nodes"][tree["gpui_focus"].as_str()?]["aria"]["label"]
        .as_str()
        .map(str::to_owned)
}

fn tab_to(scripts: &Entity<ScriptsWindow>, label: &str, cx: &mut gpui::VisualTestContext) {
    let search = scripts.read_with(cx, |scripts, cx| scripts.search.focus_handle(cx));
    cx.update(|window, cx| window.focus(&search, cx));
    for _ in 0..32 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        if focused_label(cx).as_deref() == Some(label) {
            return;
        }
    }
    panic!("{label} was unreachable by keyboard");
}

fn press_enter(cx: &mut gpui::VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    cx.run_until_parked();
}

fn settle_options(cx: &mut gpui::VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(SKUA_OPTIONS_DELAY);
    cx.run_until_parked();
}

fn skua_alias() -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let temp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(temp.join("scripts")).unwrap();
    let a = temp.join("a.cs");
    let b = temp.join("b.cs");
    let alias = temp.join("scripts/daily.cs");
    for script in [&a, &b] {
        fs::write(script, "// ScriptMain(").unwrap();
    }
    std::os::unix::fs::symlink(&a, &alias).unwrap();
    (temp, alias, a, b)
}

fn retarget(alias: &Path, target: &Path) {
    let replacement = alias.with_extension("new");
    std::os::unix::fs::symlink(target, &replacement).unwrap();
    fs::rename(replacement, alias).unwrap();
}

fn skua_script(temp: &Path, name: &str) -> PathBuf {
    let folder = temp.join("scripts");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("CoreBots.cs"), "").unwrap();
    let script = folder.join(name);
    fs::write(&script, "// ScriptMain(").unwrap();
    script
}

fn fake_skua_runner() -> Option<PathBuf> {
    use std::{env, process::Command, thread};

    const CHILD: &str = "MIRA_SKUA_INSPECT_TEST";
    let Some(temp) = env::var_os(CHILD) else {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let temp = env::temp_dir().join(format!(
            "mira-skua-inspect-{:x}",
            u64::from_ne_bytes(random)
        ));
        fs::create_dir(&temp).unwrap();
        fs::create_dir(temp.join("skua")).unwrap();
        scripting::fake_skua_runner(
            &temp.join("Resources"),
            r#"#!/bin/sh
echo "$*" >> "$MIRA_SKUA_INSPECT_TEST/calls"
[ "$1" = compile ] || exit 1
if [ "$7" = "slow.cs" ]; then
    exec /bin/sleep 30
elif [ "$7" = "empty.cs" ]; then
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[]}}}'
elif [ "$7" = "unreadable.cs" ] && [ ! -f "$MIRA_SKUA_INSPECT_TEST/recovered" ]; then
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[],"unread":"Inventory unavailable"}}}'
elif [ "${7##*/}" = "local.cs" ]; then
    helper=$(/bin/realpath "$3/Settings.cs")
    read -r count < "$helper"
    if [ -L "$3/replacement" ]; then
        /bin/mv -f "$3/replacement" "$3/Settings.cs"
    fi
    if [ -d "$MIRA_SKUA_INSPECT_TEST/staged" ]; then
        /bin/mv "$3" "$MIRA_SKUA_INSPECT_TEST/old"
        /bin/mv "$MIRA_SKUA_INSPECT_TEST/staged" "$3"
    fi
    printf '{"ok":{"assembly":"Daily.dll","class":"Daily","sources":{"%s/Settings.cs":"%s"},"options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":%s}]}}}\n' "$3" "$helper" "$count"
elif [ "$7" = "quest.cs" ]; then
    count=1
    farms=null
    if [ -f "$3/CoreFarms.cs" ]; then
        count=9
        farms=\"$(/bin/realpath "$3/CoreFarms.cs")\"
    fi
    if [ -L "$3/replacement" ]; then
        /bin/mv -f "$3/replacement" "$3/quest.cs"
    fi
    printf '{"ok":{"assembly":"Quest.dll","class":"Quest","sources":{"%s/CoreFarms.cs":%s},"options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":%s}]}}}\n' "$3" "$farms" "$count"
else
    echo '{"ok":{"assembly":"Daily.dll","class":"Daily","options":{"fields":[{"key":"Count","label":"Count","kind":"integer","default":1}]}}}'
fi"#,
        );
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap()])
            .env(CHILD, &temp)
            .env("PATH", &temp)
            .status()
            .unwrap();
        fs::remove_dir_all(temp).unwrap();
        assert!(status.success());
        return None;
    };
    let temp = PathBuf::from(temp);
    scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &temp.join("Resources"),
            temp.join("private"),
            Default::default(),
            Default::default(),
        ),
        temp.join("skua"),
        temp.join("packages"),
        temp.join("cache"),
    );
    Some(temp)
}
