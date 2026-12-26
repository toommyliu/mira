use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{
    State,
    combat::{self, CombatTarget, CtPacket},
    events::{self, TargetType},
    inventory,
    world::{self, MonMapId, MonsterQuery},
};
use crate::bridge::{self, BridgeError, Loader, Packets, packets::wire};

const SCROLL_OF_ENRAGE: i32 = 12_917;
const SCROLL_SLOT: i32 = 5;
const FOCUS: &str = "Focus";
const FOCUS_ICON: &str = "iwd1,ied1";
const ACKNOWLEDGED_WITHIN: Duration = Duration::from_secs(5);

pub(crate) fn is_focus(name: &str, icon: Option<&str>) -> bool {
    name.trim().eq_ignore_ascii_case(FOCUS) && icon.is_none_or(|icon| icon == FOCUS_ICON)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sighted {
    pub(crate) mon_map_id: MonMapId,
    pub(crate) alive: bool,
    pub(crate) focus: bool,
}

pub(crate) fn sight(
    loader: &impl Loader,
    query: &MonsterQuery,
) -> Result<Option<Sighted>, BridgeError> {
    Ok(world::monster_here(loader, query)?.map(|monster| Sighted {
        mon_map_id: monster.mon_map_id,
        alive: monster.state != Some(State::Dead),
        focus: monster
            .auras
            .iter()
            .any(|aura| is_focus(aura.name(), aura.icon())),
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readiness {
    Ready,
    Cooling(Duration),
    Unable,
}

pub(crate) fn readiness(loader: &impl Loader) -> Result<Readiness, BridgeError> {
    if loader.moves().moving() || !bridge::player::is_alive(loader)? {
        return Ok(Readiness::Unable);
    }
    let Some(slot) = inventory::row(bridge::combat::get_consumable_skill_item(loader)?) else {
        return Ok(Readiness::Unable);
    };
    if slot.positive("itemId") != Some(SCROLL_OF_ENRAGE) {
        return Ok(Readiness::Unable);
    }
    let left = bridge::combat::get_skill_cooldown_remaining(loader, SCROLL_SLOT)?;
    Ok(if left > 0 {
        Readiness::Cooling(Duration::from_millis(u64::from(left.unsigned_abs())))
    } else if slot.flag("ready") {
        Readiness::Ready
    } else {
        Readiness::Unable
    })
}

pub(crate) async fn cast(
    loader: &impl Loader,
    actions: Packets<CtPacket>,
    mon_map_id: MonMapId,
) -> Result<bool, BridgeError> {
    let Some(calm) = loader.moves().calm_now() else {
        return Ok(false);
    };
    let me = bridge::player::get_user_id(loader)?;
    let before = combat::target(loader)?;
    let dispatched = bridge::combat::cast_consumable_on_monster(
        loader,
        mon_map_id.selector(),
        SCROLL_OF_ENRAGE,
    )?;
    let landed =
        if let Some(action) = inventory::row(dispatched).and_then(|row| row.integer("actionId")) {
            actions
                .answer(ACKNOWLEDGED_WITHIN, |packet| packet.landed(action, me))
                .await
                .unwrap_or(false)
        } else {
            false
        };
    if let Some(CombatTarget::Monster(previous)) = before
        && previous.mon_map_id != mon_map_id
        && !calm.broken()
        && combat::targeting(loader, mon_map_id)?
    {
        combat::attack_id(loader, previous.mon_map_id)?;
    }
    Ok(landed)
}

#[derive(Deserialize)]
pub(super) struct Acknowledged {
    #[serde(rename = "actionResult", default)]
    pub(super) result: Option<ActionResult>,
    #[serde(rename = "actID", default, deserialize_with = "wire::integer")]
    action: Option<i64>,
    #[serde(rename = "iRes", default, deserialize_with = "wire::integer")]
    outcome: Option<i64>,
}

#[derive(Deserialize)]
pub(super) struct ActionResult {
    #[serde(rename = "actID", default, deserialize_with = "wire::integer")]
    action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "wire::text")]
    pub(super) caster: String,
    #[serde(rename = "ct", default, deserialize_with = "wire::number")]
    pub(super) milliseconds: Option<f64>,
}

#[derive(Deserialize)]
pub(super) struct Applied {
    #[serde(rename = "actID", default, deserialize_with = "wire::integer")]
    action: Option<i64>,
    #[serde(rename = "cInf", default, deserialize_with = "wire::text")]
    caster: String,
    #[serde(rename = "iRes", default, deserialize_with = "wire::integer")]
    outcome: Option<i64>,
}

impl CtPacket {
    fn landed(&self, action: i64, me: i32) -> Option<bool> {
        let single = self.sara.iter().flatten().find_map(|entry| {
            let result = entry.result.as_ref()?;
            let landed = outcome(entry.outcome)?;
            let id = if landed { result.action } else { entry.action };
            (id == Some(action) && caster(&result.caster) == Some(me)).then_some(landed)
        });
        single.or_else(|| {
            self.sarsa.iter().flatten().find_map(|entry| {
                (entry.action == Some(action) && caster(&entry.caster) == Some(me))
                    .then(|| outcome(entry.outcome))
                    .flatten()
            })
        })
    }
}

fn outcome(code: Option<i64>) -> Option<bool> {
    match code? {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}

fn caster(reference: &str) -> Option<i32> {
    let reference = reference.rsplit('>').next()?;
    match events::targets(reference).next()? {
        (TargetType::Player, id) => Some(id),
        (TargetType::Monster, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::{pin, time::timeout};

    use super::*;
    use crate::{
        bridge::{Event, Events, Response, Value},
        domain::testing::{FakeLoader, value},
    };

    fn landed(packet: serde_json::Value, action: i64) -> Option<bool> {
        Response::from(json!({ "type": "json", "dataObj": packet }).to_string())
            .read::<CtPacket>()?
            .landed(action, 28552)
    }

    #[test]
    fn a_cast_lands_only_when_the_server_answers_this_players_action() {
        let accepted = json!({ "cmd": "ct", "sara": [
            { "actionResult": { "actID": 9, "cInf": "p:28554", "tInf": "m:7" }, "iRes": 1 },
            { "actionResult": { "actID": 9, "cInf": "p:28552", "tInf": "m:7" }, "iRes": 1 },
        ] });
        assert_eq!(landed(accepted.clone(), 9), Some(true));
        assert_eq!(landed(accepted, 8), None);
        let refused = json!({ "cmd": "ct", "sara": [
            { "actionResult": { "cInf": "p:28552" }, "actID": 9, "iRes": 0 },
        ] });
        assert_eq!(landed(refused, 9), Some(false));
        let applied = json!({ "cmd": "ct", "sarsa": [
            { "actID": "9", "cInf": "p:28552", "iRes": 1, "a": [{ "tInf": "m:7" }] },
        ] });
        assert_eq!(landed(applied, 9), Some(true));
    }

    #[tokio::test]
    async fn a_moving_player_cannot_taunt() {
        let loader = FakeLoader::new(|_, _| Ok(Value::Null));
        let events = Events::default();
        let _moving = loader.moves().begin();
        assert_eq!(readiness(&loader), Ok(Readiness::Unable));
        let actions = Packets::subscribe(|wants| events.subscribe(wants));
        assert_eq!(cast(&loader, actions, MonMapId(7)).await, Ok(false));
        assert_eq!(loader.total_calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_declined_scroll_restores_only_a_target_it_changed() {
        for switched in [false, true] {
            let mut target = 3;
            let loader = FakeLoader::new(move |callback, args| match callback {
                "player.getUserId" => Ok(Value::Number(28552.0)),
                "combat.getTarget" => Ok(value(json!({ "type": "monster", "monMapId": target }))),
                "combat.castConsumableOnMonster" => {
                    if switched {
                        target = 7;
                    }
                    Ok(Value::Null)
                }
                "combat.attackMonster" => {
                    assert_eq!(args, &[MonMapId(3).selector()]);
                    Ok(Value::Bool(true))
                }
                _ => panic!("{callback}"),
            });
            let events = Events::default();
            let actions = Packets::subscribe(|wants| events.subscribe(wants));
            let now = tokio::time::Instant::now();
            assert_eq!(cast(&loader, actions, MonMapId(7)).await, Ok(false));
            assert_eq!(now.elapsed(), Duration::ZERO);
            assert_eq!(loader.count("combat.attackMonster"), usize::from(switched));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_cast_goes_back_to_its_old_target_unless_a_move_began() {
        for (moves, finishes) in [(false, false), (true, false), (true, true)] {
            let mut taunted = false;
            let loader = FakeLoader::new(move |callback, _| {
                Ok(match callback {
                    "player.getUserId" => Value::Number(28552.0),
                    "combat.getTarget" => {
                        let id = if taunted { 7 } else { 3 };
                        value(json!({ "type": "monster", "monMapId": id }))
                    }
                    "combat.castConsumableOnMonster" => {
                        taunted = true;
                        value(json!({ "actionId": 9 }))
                    }
                    _ => Value::Bool(true),
                })
            });
            let events = Events::default();
            let cast = cast(
                &loader,
                Packets::subscribe(|wants| events.subscribe(wants)),
                MonMapId(7),
            );
            pin!(cast);
            assert!(timeout(Duration::from_secs(1), &mut cast).await.is_err());

            let mut moving = moves.then(|| loader.moves().begin());
            if finishes {
                moving.take();
            }
            events.publish(&Event::ExtensionResponse {
                packet: json!({ "type": "json", "dataObj": { "cmd": "ct", "sara": [
                    { "actionResult": { "actID": 9, "cInf": "p:28552", "tInf": "m:7" }, "iRes": 1 },
                ] } })
                .to_string()
                .into(),
            });
            assert_eq!(cast.await, Ok(true));
            assert_eq!(
                loader.count("combat.attackMonster"),
                usize::from(!moves),
                "moves {moves}, finishes {finishes}"
            );
        }
    }

    #[test]
    fn focus_is_the_scrolls_taunt_unless_its_icon_says_otherwise() {
        assert!(is_focus(" focus ", Some("iwd1,ied1")));
        assert!(is_focus("Focus", None));
        assert!(!is_focus("Focus", Some("isp1")));
        assert!(!is_focus("Focused", None));
    }
}
