use std::time::Duration;

pub mod api;
pub mod aura;
pub mod combat;
pub mod enhancement;
pub mod event;
pub mod faction;
pub mod inventory;
pub mod map;
pub mod party;
pub mod player;
pub mod quest;
pub mod rank;
pub mod room;
pub mod session;
pub mod shop;
pub mod world;

pub use api::{Account, ApiError, HttpClient, Server, Token};
pub use aura::{Actor, Aura, AuraValue, Auras, HudAura, StatEffect};
pub use combat::Readiness;
pub use enhancement::Enhancement;
pub use event::{Direction, Event, NoticeKind, Place};
pub use faction::Faction;
pub use inventory::{DropOffer, Item, ItemDetails, ItemInfo, Pool, TempItem};
pub use mira_protocol::packet::Aim;
pub use mira_protocol::{
    AreaId, CharItemId, EntityId, FactionId, ItemId, MapItemId, MonId, MonMapId, QuestId, ShopId,
    ShopItemId,
};
pub use player::{BoostKind, Boosts, Me, Origin, Skill, SkillDetails, SkillTarget, Stats};
pub use quest::{
    Quest, QuestItem, QuestPeriod, QuestProgress, QuestReward, QuestStatus, RewardKind, TurnInError,
};
pub use room::{CombatState, Monster, Player, PlayerPatch, Room, Spot};
pub use session::{
    ActionError, ActionId, Aggro, CounterHold, DEFAULT_CLIENT_VERSION, Disconnect, Handle, Jump,
    Load, Locate, MapCache, Options, Pending, Phase, Reconnect, Update, spawn,
};
pub use shop::{MergeCost, PurchaseRefusal, Shop, ShopItem};
pub use world::{ActionLock, Settings, SkillTiming, World};

pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
