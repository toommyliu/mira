use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction};
use mira_ui::{components::format_keystroke, keyboard};

use super::{
    LoadScript, OpenCombatProfiles, OpenManager, OpenTool, ToggleGrid, ToggleSidebar, Tool,
    client::ToggleTabMenu,
    game_bar::{
        GameOption, OpenBank, OpenJump, ToggleAutoAttack, ToggleInterfaceRendering,
        ToggleMinimalRendering, ToggleOption, ToggleOptionsMenu, ToggleScript,
    },
    settings::ToggleRedact,
};
use crate::settings::{self, Shortcut};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Category {
    View,
    Scripts,
    Game,
    Options,
    Windows,
}

impl Category {
    pub(crate) const ALL: [Category; 5] = [
        Category::View,
        Category::Scripts,
        Category::Game,
        Category::Options,
        Category::Windows,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Category::View => "View",
            Category::Scripts => "Scripts",
            Category::Game => "Client",
            Category::Options => "Client options",
            Category::Windows => "Windows",
        }
    }
}

impl Shortcut {
    fn option(self) -> Option<GameOption> {
        Some(match self {
            Shortcut::InfiniteRange => GameOption::InfiniteRange,
            Shortcut::ProvokeCell => GameOption::ProvokeCell,
            Shortcut::EnemyMagnet => GameOption::EnemyMagnet,
            Shortcut::HidePlayers => GameOption::HidePlayers,
            Shortcut::SkipCutscenes => GameOption::SkipCutscenes,
            Shortcut::Animations => GameOption::Animations,
            Shortcut::Collisions => GameOption::Collisions,
            Shortcut::Ads => GameOption::Ads,
            Shortcut::AntiCounter => GameOption::AntiCounter,
            Shortcut::AntiAfk => GameOption::AntiAfk,
            Shortcut::AutoZone => GameOption::AutoZone,
            _ => return None,
        })
    }

    fn tool(self) -> Option<Tool> {
        Some(match self {
            Shortcut::Scripts => Tool::Scripts,
            Shortcut::Environment => Tool::Environment,
            Shortcut::LoaderGrabber => Tool::LoaderGrabber,
            Shortcut::Packets => Tool::Packets,
            _ => return None,
        })
    }

    pub(crate) fn category(self) -> Category {
        match self {
            Shortcut::Sidebar | Shortcut::GridView | Shortcut::TabMenu | Shortcut::Redact => {
                Category::View
            }
            Shortcut::LoadScript | Shortcut::StartStopScript => Category::Scripts,
            Shortcut::AutoAttack | Shortcut::Bank | Shortcut::Jump => Category::Game,
            Shortcut::OptionsMenu
            | Shortcut::MinimalRendering
            | Shortcut::InterfaceOnlyRendering => Category::Options,
            _ if self.option().is_some() => Category::Options,
            _ => Category::Windows,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        if let Some(option) = self.option() {
            return option.label();
        }
        if let Some(tool) = self.tool() {
            return tool.label();
        }
        match self {
            Shortcut::LoadScript => "Load script",
            Shortcut::StartStopScript => "Run or stop script",
            Shortcut::AutoAttack => "Auto attack",
            Shortcut::Bank => "Bank",
            Shortcut::Jump => "Jump",
            Shortcut::OptionsMenu => "Options menu",
            Shortcut::MinimalRendering => "Minimal rendering",
            Shortcut::InterfaceOnlyRendering => "Interface-only rendering",
            Shortcut::Sidebar => "Sidebar",
            Shortcut::GridView => "Grid view",
            Shortcut::TabMenu => "Tab menu",
            Shortcut::Redact => "Redact",
            Shortcut::Manager => "Manager",
            Shortcut::CombatProfiles => "Combat profiles",
            _ => unreachable!("{self:?} is a game option"),
        }
    }

    fn action(self) -> Box<dyn Action> {
        if let Some(option) = self.option() {
            return Box::new(ToggleOption(option));
        }
        if let Some(tool) = self.tool() {
            return Box::new(OpenTool(tool));
        }
        match self {
            Shortcut::LoadScript => Box::new(LoadScript),
            Shortcut::StartStopScript => Box::new(ToggleScript),
            Shortcut::AutoAttack => Box::new(ToggleAutoAttack),
            Shortcut::Bank => Box::new(OpenBank),
            Shortcut::Jump => Box::new(OpenJump),
            Shortcut::OptionsMenu => Box::new(ToggleOptionsMenu),
            Shortcut::MinimalRendering => Box::new(ToggleMinimalRendering),
            Shortcut::InterfaceOnlyRendering => Box::new(ToggleInterfaceRendering),
            Shortcut::Sidebar => Box::new(ToggleSidebar),
            Shortcut::GridView => Box::new(ToggleGrid),
            Shortcut::TabMenu => Box::new(ToggleTabMenu),
            Shortcut::Redact => Box::new(ToggleRedact),
            Shortcut::Manager => Box::new(OpenManager),
            Shortcut::CombatProfiles => Box::new(OpenCombatProfiles),
            _ => unreachable!("{self:?} is a game option"),
        }
    }

    pub(crate) fn default_keystroke(self) -> Option<Keystroke> {
        Keystroke::parse(self.default_keys()?).ok()
    }

    fn owns(self, binding: &KeyBinding) -> bool {
        binding.action().partial_eq(self.action().as_ref())
    }
}

pub(super) const GAME_TEXT: &str = "GameText";

const GAME_TEXT_PREDICATE: KeyBindingContextPredicate =
    KeyBindingContextPredicate::Identifier(gpui::SharedString::new_static(GAME_TEXT));

pub(super) fn blocks_menu_key(key: &Keystroke, cx: &App) -> bool {
    (key.modifiers.platform || key.modifiers.control || key.key_char.is_none())
        && cx.key_bindings().borrow().bindings().any(|binding| {
            binding.match_keystrokes(std::slice::from_ref(key)) == Some(false)
                && binding.predicate().as_deref() == Some(&GAME_TEXT_PREDICATE)
        })
}

pub(crate) fn apply(cx: &mut App) {
    let game_text = Rc::new(GAME_TEXT_PREDICATE);
    let os = cx.platform_info().os;
    let overrides = settings::shortcuts(cx);
    let bindings: Vec<_> = Shortcut::ALL
        .iter()
        .filter_map(|&shortcut| {
            let keys = shortcut.keys(overrides)?;
            let typed = Keystroke::parse_with_os(keys, os)
                .map(|keys| keyboard::typed(&keys).unparse(os))
                .unwrap_or_else(|_| keys.to_owned());
            let bind = |action, context| {
                KeyBinding::load(&typed, action, context, false, None, cx)
                    .inspect_err(|error| tracing::warn!(%error, keys, "couldn't bind a shortcut"))
                    .ok()
            };
            Some([
                bind(shortcut.action(), None)?,
                bind(Box::new(NoAction), Some(game_text.clone()))?,
            ])
        })
        .flatten()
        .collect();
    let keymap = cx.key_bindings();
    {
        let mut keymap = keymap.borrow_mut();
        let fixed: Vec<_> = keymap
            .bindings()
            .filter(|binding| binding.predicate().as_deref() != Some(&GAME_TEXT_PREDICATE))
            .filter(|binding| !Shortcut::ALL.iter().any(|shortcut| shortcut.owns(binding)))
            .cloned()
            .collect();
        keymap.clear();
        keymap.add_bindings(bindings);
        keymap.add_bindings(fixed);
    }
}

pub(crate) fn reserved(keys: &str, cx: &App) -> bool {
    let Ok(wanted) = Keystroke::parse_with_os(keys, cx.platform_info().os) else {
        return false;
    };
    let wanted = keyboard::typed(&wanted);
    cx.key_bindings().borrow().bindings().any(|binding| {
        binding.predicate().is_none()
            && !Shortcut::ALL.iter().any(|shortcut| shortcut.owns(binding))
            && matches!(binding.keystrokes(), [only] if same(only.inner(), &wanted))
    })
}

fn same(a: &Keystroke, b: &Keystroke) -> bool {
    a.key == b.key && a.modifiers == b.modifiers
}

pub(crate) fn keys_for(action: &dyn Action, cx: &App) -> Option<gpui::SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next_back()?;
    Some(format_keystroke(binding.keystrokes().first()?.inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_has_a_label_and_its_own_action() {
        for (index, shortcut) in Shortcut::ALL.iter().enumerate() {
            assert!(!shortcut.label().is_empty());
            for other in &Shortcut::ALL[index + 1..] {
                assert!(
                    !shortcut.action().partial_eq(other.action().as_ref()),
                    "{shortcut:?} and {other:?} share an action"
                );
            }
        }
    }

    #[gpui::test]
    fn saved_shortcuts_replace_the_defaults_they_override(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"appearance":"light","shortcuts":{"follower":"cmd-shift-f","packets":"cmd-shift-k","bank":null,"jump":"cmd-c","interfaceOnlyRendering":"cmd-i"}}"#,
        )
        .unwrap();
        cx.update(|cx| {
            mira_ui::init(cx);
            settings::init(path.clone(), cx);
            crate::windows::settings::bind_actions(cx);
            apply(cx);
            apply(cx);
            assert_eq!(
                keys_for(&OpenTool(Tool::Packets), cx).as_deref(),
                Some("⇧⌘K")
            );
            assert_eq!(keys_for(&OpenBank, cx), None);
            assert_eq!(
                keys_for(&ToggleInterfaceRendering, cx).as_deref(),
                Some("⌘I")
            );
            assert_eq!(keys_for(&ToggleScript, cx).as_deref(), Some("⌘R"));
            assert!(!reserved("cmd-shift-p", cx));
            assert!(reserved("cmd-,", cx));
            assert!(!reserved("cmd-c", cx));
            let copy = |contexts: &[&str]| {
                let contexts: Vec<_> = contexts
                    .iter()
                    .map(|context| gpui::KeyContext::parse(context).unwrap())
                    .collect();
                let (bindings, _) = cx
                    .key_bindings()
                    .borrow()
                    .bindings_for_input(&[Keystroke::parse("cmd-c").unwrap()], &contexts);
                bindings[0].action().boxed_clone()
            };
            assert!(
                copy(&["FocusScope", "Input"]).partial_eq(&mira_ui::primitives::text_field::Copy)
            );
            assert!(copy(&["FocusScope"]).partial_eq(&OpenJump));
            assert!(copy(&[]).partial_eq(&OpenJump));
            let bound = cx.key_bindings().borrow().bindings().count();
            apply(cx);
            assert_eq!(cx.key_bindings().borrow().bindings().count(), bound);
        });
        cx.run_until_parked();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["appearance"], "light");
        assert!(saved["shortcuts"].get("follower").is_none());
    }
}
