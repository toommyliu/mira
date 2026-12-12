use serde::{Deserialize, Deserializer};

use super::{
    boosts, drops,
    game_settings::{RenderingMode, Settings},
    quests,
};
use crate::domain::inventory::ItemQuery;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunConfig {
    pub(super) settings: Option<SettingsPatch>,
    pub(super) drops: Option<Registry<ItemQuery, DropPatch>>,
    pub(super) quests: Option<Registry<quests::Registered, QuestPatch>>,
    pub(super) boosts: Option<Registry<ItemQuery, BoostPatch>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registry<T, C> {
    #[serde(default = "Vec::new")]
    pub(super) register: Vec<T>,
    #[serde(flatten)]
    pub(super) config: C,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SettingsPatch {
    pub(crate) infinite_range: Option<bool>,
    pub(crate) provoke_cell: Option<bool>,
    pub(crate) enemy_magnet: Option<bool>,
    pub(crate) skip_cutscenes: Option<bool>,
    pub(crate) hide_players: Option<bool>,
    pub(crate) rendering: Option<RenderingMode>,
    pub(crate) animations: Option<bool>,
    pub(crate) collisions: Option<bool>,
    pub(crate) ads: Option<bool>,
    #[serde(default, deserialize_with = "rounded")]
    pub(crate) walk_speed: Option<u32>,
    #[serde(default, deserialize_with = "rounded")]
    pub(crate) frame_rate: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) custom_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) custom_guild: Option<Option<String>>,
    pub(crate) anti_counter: Option<bool>,
    pub(crate) anti_afk: Option<bool>,
    pub(crate) auto_zone: Option<bool>,
}

macro_rules! settings_fields {
    ($($field:ident),* $(,)?) => {
        impl SettingsPatch {
            pub(crate) fn apply(self, settings: &mut Settings) {
                $(apply(&mut settings.$field, self.$field);)*
                if let Some(mode) = self.rendering {
                    settings.rendering.set(mode);
                }
            }

            pub(super) fn merge(&mut self, patch: Self) {
                $(self.$field = patch.$field.or(self.$field.take());)*
                self.rendering = patch.rendering.or(self.rendering);
                self.frame_rate = patch.frame_rate.or(self.frame_rate);
            }

            pub(super) fn clear_changed(&mut self, before: &Settings, after: &Settings) {
                $(if before.$field != after.$field {
                    self.$field = None;
                })*
                if before.rendering != after.rendering {
                    self.rendering = None;
                }
            }
        }
    };
}

settings_fields!(
    infinite_range,
    provoke_cell,
    enemy_magnet,
    skip_cutscenes,
    hide_players,
    animations,
    collisions,
    ads,
    walk_speed,
    custom_name,
    custom_guild,
    anti_counter,
    anti_afk,
    auto_zone,
);

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QuestPatch {
    pub(crate) enabled: Option<bool>,
    pub(crate) accept_rewards: Option<bool>,
    pub(crate) accept_requirements: Option<bool>,
}

impl QuestPatch {
    pub(crate) fn apply(self, config: &mut quests::Config) {
        apply(&mut config.enabled, self.enabled);
        apply(&mut config.accept_rewards, self.accept_rewards);
        apply(&mut config.accept_requirements, self.accept_requirements);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DropPatch {
    pub(crate) enabled: Option<bool>,
    pub(crate) accept_ac: Option<bool>,
    pub(crate) accept_ac_member_only: Option<bool>,
    pub(crate) accept_non_ac: Option<bool>,
    pub(crate) accept_non_ac_member_only: Option<bool>,
    pub(crate) reject_others: Option<bool>,
}

impl DropPatch {
    pub(crate) fn apply(self, config: &mut drops::Config) {
        apply(&mut config.enabled, self.enabled);
        apply(&mut config.accept_ac, self.accept_ac);
        apply(
            &mut config.accept_ac_member_only,
            self.accept_ac_member_only,
        );
        apply(&mut config.accept_non_ac, self.accept_non_ac);
        apply(
            &mut config.accept_non_ac_member_only,
            self.accept_non_ac_member_only,
        );
        apply(&mut config.reject_others, self.reject_others);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BoostPatch {
    pub(crate) enabled: Option<bool>,
}

impl BoostPatch {
    pub(crate) fn apply(self, config: &mut boosts::Config) {
        apply(&mut config.enabled, self.enabled);
    }
}

pub(crate) fn rounded<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.map(|number| number.round() as u32))
}

pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub(crate) fn apply<T>(field: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *field = value;
    }
}
