use std::time::Duration;

pub mod aura;
pub mod combat;
pub mod event;
pub mod faction;
pub mod map;
pub mod party;
pub mod player;
pub mod rank;
pub mod room;

pub use aura::{Actor, Aura, AuraValue, Auras, HudAura, StatEffect};
pub use combat::Readiness;
pub use event::{Direction, Event, NoticeKind, Place};
pub use faction::Faction;
pub use mira_protocol::packet::Aim;
pub use mira_protocol::{
    AreaId, CharItemId, EntityId, FactionId, ItemId, MapItemId, MonId, MonMapId, QuestId, ShopId,
    ShopItemId,
};
pub use player::{BoostKind, Boosts, Me, Origin, Skill, SkillDetails, SkillTarget, Stats};
pub use room::{CombatState, Monster, Player, PlayerPatch, Room, Spot};

pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
