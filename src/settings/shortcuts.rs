use std::collections::BTreeMap;

use serde::de::value::StringDeserializer;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Shortcut {
    LoadScript,
    StartStopScript,
    AutoAttack,
    Bank,
    Jump,
    OptionsMenu,
    InfiniteRange,
    ProvokeCell,
    EnemyMagnet,
    HidePlayers,
    SkipCutscenes,
    Animations,
    Collisions,
    Ads,
    AntiCounter,
    AntiAfk,
    AutoZone,
    MinimalRendering,
    InterfaceOnlyRendering,
    Sidebar,
    GridView,
    TabMenu,
    Redact,
    Manager,
    Scripts,
    CombatProfiles,
    Environment,
    LoaderGrabber,
    Packets,
}

pub(crate) type Overrides = BTreeMap<Shortcut, Option<String>>;

impl Shortcut {
    pub(crate) const ALL: [Shortcut; 29] = [
        Shortcut::LoadScript,
        Shortcut::StartStopScript,
        Shortcut::AutoAttack,
        Shortcut::Bank,
        Shortcut::Jump,
        Shortcut::OptionsMenu,
        Shortcut::InfiniteRange,
        Shortcut::ProvokeCell,
        Shortcut::EnemyMagnet,
        Shortcut::HidePlayers,
        Shortcut::SkipCutscenes,
        Shortcut::Animations,
        Shortcut::Collisions,
        Shortcut::Ads,
        Shortcut::AntiCounter,
        Shortcut::AntiAfk,
        Shortcut::AutoZone,
        Shortcut::MinimalRendering,
        Shortcut::InterfaceOnlyRendering,
        Shortcut::Sidebar,
        Shortcut::GridView,
        Shortcut::TabMenu,
        Shortcut::Redact,
        Shortcut::Manager,
        Shortcut::Scripts,
        Shortcut::CombatProfiles,
        Shortcut::Environment,
        Shortcut::LoaderGrabber,
        Shortcut::Packets,
    ];

    pub(crate) fn default_keys(self) -> Option<&'static str> {
        Some(match self {
            Shortcut::LoadScript => "cmd-o",
            Shortcut::StartStopScript => "cmd-r",
            Shortcut::Bank => "cmd-b",
            Shortcut::OptionsMenu => "cmd-shift-,",
            Shortcut::InfiniteRange => "alt-i",
            Shortcut::MinimalRendering => "cmd-l",
            Shortcut::Sidebar => "ctrl-cmd-s",
            Shortcut::GridView => "ctrl-cmd-g",
            Shortcut::TabMenu => "cmd-k",
            _ => return None,
        })
    }

    pub(crate) fn keys(self, overrides: &Overrides) -> Option<&str> {
        match overrides.get(&self) {
            Some(chosen) => chosen.as_deref(),
            None => self.default_keys(),
        }
    }

    pub(crate) fn conflict(self, keys: &str, overrides: &Overrides) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|&other| other != self && other.keys(overrides) == Some(keys))
    }

    pub(crate) fn is_default(self, overrides: &Overrides) -> bool {
        !overrides.contains_key(&self)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    Reserved,
    Shortcut(Shortcut),
}

pub(crate) fn assign(
    overrides: &mut Overrides,
    shortcut: Shortcut,
    keys: Option<String>,
    reserved: impl Fn(&str) -> bool,
) -> Result<(), Taken> {
    if let Some(keys) = &keys {
        if reserved(keys) {
            return Err(Taken::Reserved);
        }
        if let Some(other) = shortcut.conflict(keys, overrides) {
            return Err(Taken::Shortcut(other));
        }
    }
    set(overrides, shortcut, keys);
    Ok(())
}

pub(super) fn serialize<S: Serializer>(overrides: &Overrides, to: S) -> Result<S::Ok, S::Error> {
    to.collect_map(
        Shortcut::ALL
            .iter()
            .map(|&shortcut| (shortcut, shortcut.keys(overrides))),
    )
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Overrides, D::Error> {
    let saved = BTreeMap::<String, Option<String>>::deserialize(from)?;
    let mut chosen: Overrides = saved
        .into_iter()
        .filter_map(|(name, keys)| {
            let shortcut = Shortcut::deserialize(StringDeserializer::<D::Error>::new(name)).ok()?;
            Some((shortcut, keys))
        })
        .collect();
    let crowded_out: Vec<_> = Shortcut::ALL
        .into_iter()
        .filter(|shortcut| !chosen.contains_key(shortcut))
        .filter(|shortcut| {
            let default = shortcut.default_keys();
            default.is_some() && chosen.values().any(|keys| keys.as_deref() == default)
        })
        .collect();
    chosen.extend(crowded_out.into_iter().map(|shortcut| (shortcut, None)));
    chosen.retain(|shortcut, keys| keys.as_deref() != shortcut.default_keys());
    Ok(chosen)
}

fn set(overrides: &mut Overrides, shortcut: Shortcut, keys: Option<String>) {
    if keys.as_deref() == shortcut.default_keys() {
        overrides.remove(&shortcut);
    } else {
        overrides.insert(shortcut, keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_cant_take_keys_another_uses_and_back_to_default_saves_nothing() {
        let mut overrides = Overrides::new();
        let free = |_: &str| false;
        assert_eq!(
            assign(&mut overrides, Shortcut::Bank, Some("cmd-r".into()), free),
            Err(Taken::Shortcut(Shortcut::StartStopScript))
        );
        assert_eq!(Shortcut::StartStopScript.keys(&overrides), Some("cmd-r"));

        assign(&mut overrides, Shortcut::StartStopScript, None, free).unwrap();
        assign(&mut overrides, Shortcut::Bank, Some("cmd-r".into()), free).unwrap();
        assert_eq!(Shortcut::Bank.keys(&overrides), Some("cmd-r"));

        assign(&mut overrides, Shortcut::Bank, Some("cmd-b".into()), free).unwrap();
        assign(
            &mut overrides,
            Shortcut::StartStopScript,
            Some("cmd-r".into()),
            free,
        )
        .unwrap();
        assert!(overrides.is_empty());

        assign(
            &mut overrides,
            Shortcut::InterfaceOnlyRendering,
            Some("cmd-i".into()),
            free,
        )
        .unwrap();
        assign(&mut overrides, Shortcut::InterfaceOnlyRendering, None, free).unwrap();
        assert!(overrides.is_empty());
    }

    #[test]
    fn keys_the_app_already_uses_are_refused() {
        let mut overrides = Overrides::new();
        let taken = assign(
            &mut overrides,
            Shortcut::Bank,
            Some("cmd-q".into()),
            |keys| keys == "cmd-q",
        );
        assert_eq!(taken, Err(Taken::Reserved));
        assert_eq!(Shortcut::Bank.keys(&overrides), Some("cmd-b"));
    }

    #[test]
    fn every_shortcut_saves_its_keys_under_a_plain_name_and_loads_back_as_changes() {
        let mut overrides = Overrides::new();
        overrides.insert(Shortcut::StartStopScript, Some("cmd-k".into()));
        overrides.insert(Shortcut::Bank, None);
        let saved = serialize(&overrides, serde_json::value::Serializer).unwrap();
        let saved = saved.as_object().unwrap();
        assert_eq!(saved.len(), Shortcut::ALL.len());
        assert_eq!(saved["startStopScript"], "cmd-k");
        assert_eq!(saved["bank"], serde_json::Value::Null);
        assert_eq!(saved["loadScript"], "cmd-o");
        assert_eq!(saved["jump"], serde_json::Value::Null);
        assert_eq!(saved["interfaceOnlyRendering"], serde_json::Value::Null);
        let loaded = deserialize(serde_json::Value::Object(saved.clone())).unwrap();
        assert_eq!(loaded, overrides);
    }

    #[test]
    fn a_shortcut_missing_from_the_file_leaves_its_default_keys_to_whoever_saved_them() {
        let load = |saved| deserialize::<serde_json::Value>(saved).unwrap();
        let taken = load(serde_json::json!({ "autoAttack": "cmd-k" }));
        assert_eq!(Shortcut::AutoAttack.keys(&taken), Some("cmd-k"));
        assert_eq!(Shortcut::TabMenu.keys(&taken), None);

        let free = load(serde_json::json!({ "autoAttack": "cmd-j" }));
        assert_eq!(Shortcut::TabMenu.keys(&free), Some("cmd-k"));
    }
}
