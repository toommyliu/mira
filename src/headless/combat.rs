use mira_protocol::{
    ItemId, MonMapId, World,
    encode::{AUTO_ATTACK_SLOT, Action, CONSUMABLE_SLOT, Target},
    world::{Aura, Auras, Player, Skill},
};

use super::{
    ProtocolBackend, Result, field, list, object, optional,
    player::{auras, player_row},
    world::{available, definition, find, monster_row},
};
use crate::{
    bridge::{CombatBackend, Value},
    domain::same_name,
};

pub(super) const SLOTS: [&str; 6] = [AUTO_ATTACK_SLOT, "a1", "a2", "a3", "a4", CONSUMABLE_SLOT];
pub(super) const AUTO_ATTACK: usize = 0;
pub(super) const CONSUMABLE: usize = 5;

pub(super) fn player(w: &World, id: mira_protocol::EntityId) -> Option<&Player> {
    w.room.players.values().find(|p| p.uid == Some(id))
}

pub(super) fn enemy(w: &World, target: Target) -> bool {
    match target {
        Target::Monster(id) => {
            w.room.monsters.get(&id).is_some_and(|m| {
                available(w, m) && m.vitals.hp.unwrap_or_default() > 0 && !m.friendly
            })
        }
        Target::Player(id) => player(w, id).is_some_and(|p| {
            w.room.pvp_team.is_some()
                && p.pvp_team != w.room.pvp_team
                && p.vitals.hp.unwrap_or_default() > 0
                && w.me().is_some_and(|me| me.cell == p.cell)
        }),
    }
}

pub(super) fn target_auras(w: &World) -> Option<&Auras> {
    match w.target? {
        Target::Monster(id) => Some(&w.room.monsters.get(&id)?.auras),
        Target::Player(id) => Some(&player(w, id)?.auras),
    }
}

pub(super) fn disabling_auras(me: &Player, now: i64) -> impl Iterator<Item = &Aura> {
    me.auras.active(now).filter(|a| {
        matches!(
            a.category.as_str(),
            "stun" | "stone" | "paralyze" | "disable" | "disabled"
        )
    })
}

struct Fight<'a> {
    w: &'a World,
    me: &'a Player,
    now: i64,
    casting: u8,
    disabled: bool,
}

impl<'a> Fight<'a> {
    fn new(w: &'a World, now: i64, casting: u8) -> Option<Self> {
        let me = w.me()?;
        let disabled = me.vitals.dead() || disabling_auras(me, now).next().is_some();
        Some(Self {
            w,
            me,
            now,
            casting,
            disabled,
        })
    }

    fn cooldown(&self, slot: &str, skill: &Skill) -> i32 {
        let skills = &self.w.skills;
        let own = skill
            .last_use_ms
            .map(|t| t.saturating_add(skills.cooldown_ms(slot).unwrap_or_default()));
        let gcd = if skill.auto {
            None
        } else {
            skills.gcd_until_ms
        };
        own.max(gcd).map_or(0, |end| {
            end.saturating_sub(self.now).clamp(0, i32::MAX.into()) as i32
        })
    }

    fn potion_ready(&self, skill: &Skill) -> bool {
        skill.item.is_some()
            && self
                .w
                .skills
                .consumable_pending_since
                .is_none_or(|at| self.now.saturating_sub(at) > 5000)
    }

    fn accepts(&self, skill: &Skill, target: Target) -> bool {
        if !enemy(self.w, target) {
            return false;
        }
        match target {
            Target::Monster(id) if !skill.filter.is_empty() => {
                definition(self.w, &self.w.room.monsters[&id])
                    .is_some_and(|def| same_name(&skill.filter, &def.race))
            }
            _ => true,
        }
    }

    fn castable(
        &self,
        index: usize,
        skill: &Skill,
        target: Option<Target>,
        ignore_target: bool,
    ) -> bool {
        if self.disabled
            || self.casting & (1 << index) != 0
            || !skill.unlocked
            || skill.locked
            || skill.skill_lock
            || (index == CONSUMABLE && !self.potion_ready(skill))
        {
            return false;
        }
        let cost = self.w.skills.stats.get("$cmc").copied().unwrap_or(1.);
        if (f64::from(skill.mana) * cost).round() as i64 > self.me.vitals.mp.unwrap_or_default() {
            return false;
        }
        if let Some(sp) = skill.spirit
            && !self.me.auras.active(self.now).any(|a| {
                a.name.as_str() == "Spirit Power" && a.value.is_some_and(|v| v >= f64::from(sp))
            })
        {
            return false;
        }
        if let Some(pet) = &skill.required_pet
            && !self
                .w
                .inventory
                .items
                .iter()
                .any(|item| item.equipped && item.slot == "pe" && item.meta.contains(pet))
        {
            return false;
        }
        ignore_target
            || matches!(skill.target.as_str(), "s" | "f")
            || target.is_some_and(|t| self.accepts(skill, t))
    }

    fn targets(
        &self,
        index: usize,
        skill: &Skill,
        selected: Option<Target>,
    ) -> Option<Vec<Target>> {
        if !self.castable(index, skill, selected, false)
            || !self.w.skills.ready(SLOTS[index], self.now)
        {
            return None;
        }
        let count = skill.max_targets.max(1) as usize;
        let targets = match skill.target.as_str() {
            "s" => vec![Target::Player(self.w.uid?)],
            "f" => std::iter::once(Target::Player(self.w.uid?))
                .chain(
                    self.allies()
                        .filter(|p| p.pvp_team == self.me.pvp_team)
                        .filter_map(|p| p.uid.map(Target::Player)),
                )
                .take(count)
                .collect(),
            _ => {
                let primary = selected?;
                std::iter::once(primary)
                    .chain(
                        self.w
                            .room
                            .monsters
                            .keys()
                            .copied()
                            .map(Target::Monster)
                            .filter(|&t| t != primary && self.accepts(skill, t)),
                    )
                    .take(count)
                    .collect()
            }
        };
        (targets.len() >= skill.min_targets as usize).then_some(targets)
    }

    fn allies(&self) -> impl Iterator<Item = &Player> {
        self.w.room.players.values().filter(|p| {
            !std::ptr::eq(*p, self.me) && p.cell == self.me.cell && p.vitals.hp.unwrap_or(0) > 0
        })
    }

    fn snapshot(&self, own: bool, target: bool, allies: bool, mask: i32) -> Value {
        let skills = list(SLOTS.iter().enumerate().map(|(i, &slot)| {
            if mask & (1 << i) == 0 {
                return Value::Null;
            }
            let Some(skill) = self.w.skills.active.get(slot) else {
                return Value::Null;
            };
            object([
                field("cooldown", self.cooldown(slot, skill)),
                field("castable", self.castable(i, skill, self.w.target, false)),
            ])
        }));
        let target = if target {
            target_auras(self.w).map(|a| object([field("auras", auras(a, self.now))]))
        } else {
            None
        };
        let allies = allies.then(|| {
            list(self.allies().map(|p| {
                object([
                    field("hp", optional(p.vitals.hp)),
                    field("maxHp", optional(p.vitals.max_hp)),
                ])
            }))
        });
        let v = self.me.vitals;
        object([
            field("hp", optional(v.hp)),
            field("maxHp", optional(v.max_hp)),
            field("mp", optional(v.mp)),
            field("maxMp", optional(v.max_mp)),
            field("skills", skills),
            field(
                "auras",
                optional(own.then(|| auras(&self.me.auras, self.now))),
            ),
            field("target", optional(target)),
            field("allies", optional(allies)),
        ])
    }
}

impl ProtocolBackend<'_> {
    fn fight<T>(&self, read: impl FnOnce(Fight<'_>) -> Option<T>) -> Option<T> {
        let link = self.connection().ok()?;
        let now = self.session.now();
        let casting = link.client.casting.get();
        link.handle
            .with_world(|w| read(Fight::new(w, now, casting)?))
    }

    pub(super) fn skill_ready(&self, index: i32, ignore_target: bool) -> bool {
        let index = index as usize;
        self.fight(|f| {
            let slot = *SLOTS.get(index)?;
            let skill = f.w.skills.active.get(slot)?;
            Some(
                f.castable(index, skill, f.w.target, ignore_target)
                    && f.w.skills.ready(slot, f.now),
            )
        })
        .unwrap_or(false)
    }

    pub(super) fn engage(&self, target: Target) -> Result<()> {
        let link = self.connection()?;
        link.handle
            .set_target(Some(target))
            .map_err(|e| self.error(e))?;
        link.client.engaged.set(Some(target));
        self.update_combat(&link)
    }

    pub(super) fn cast(
        &self,
        index: usize,
        selector: Option<&Value>,
        expected: Option<ItemId>,
        force: bool,
    ) -> Result<Option<(u8, Target)>> {
        let Some(&slot) = SLOTS.get(index) else {
            return Ok(None);
        };
        let prepared = self.fight(|f| {
            let w = f.w;
            let skill = w.skills.active.get(slot)?;
            if expected.is_some() && (skill.item != expected || f.casting != 0) {
                return None;
            }
            let target = match selector {
                Some(selector) => Some(Target::Monster(find(w, selector, true, true)?)),
                None if force && w.target.is_none() => w
                    .room
                    .monsters
                    .keys()
                    .map(|&id| Target::Monster(id))
                    .find(|&t| f.accepts(skill, t)),
                None => w.target,
            };
            let targets = f.targets(index, skill, target)?;
            let action = if index == CONSUMABLE {
                Action::Item(skill.item?)
            } else {
                Action::Skill(slot)
            };
            Some((action, targets, target, skill.target == "h"))
        });
        let Some((action, targets, selected, hostile)) = prepared else {
            return Ok(None);
        };
        let link = self.connection()?;
        let primary = targets[0];
        let (id, sent) = link
            .handle
            .queue_cast(action, targets)
            .map_err(|e| self.error(e))?;
        let pending = link.clone();
        let session = self.session.clone();
        link.client
            .casting
            .set(link.client.casting.get() | (1 << index));
        self.session
            .submit(async move {
                let result = sent.await;
                pending
                    .client
                    .casting
                    .set(pending.client.casting.get() & !(1 << index));
                if result.is_ok() && index == AUTO_ATTACK {
                    session.auto_attack(&pending);
                }
                result
            })
            .map_err(|e| self.error(e))?;
        if selected.is_some() && (selector.is_some() || force) {
            link.handle
                .set_target(selected)
                .map_err(|e| self.error(e))?;
        }
        if hostile {
            link.client.engaged.set(Some(primary));
            if index != AUTO_ATTACK {
                self.session.auto_attack(&link);
            }
        }
        Ok(Some((id.value(), primary)))
    }
}

impl CombatBackend for ProtocolBackend<'_> {
    fn has_target(&self) -> Result<bool> {
        Ok(self.read(|w| w.target.is_some_and(|t| enemy(w, t))))
    }

    fn get_target(&self) -> Result<Value> {
        let now = self.session.now();
        Ok(self.read(|w| {
            let (kind, mut row) = match w.target {
                Some(Target::Monster(id)) => ("monster", monster_row(w, id, now)),
                Some(Target::Player(id)) => (
                    "player",
                    optional(player(w, id).map(|p| player_row(p, now))),
                ),
                None => return Value::Null,
            };
            if let Value::Object(fields) = &mut row {
                fields.insert("type".into(), kind.into());
            }
            row
        }))
    }

    fn attack_monster(&self, selector: Value) -> Result<bool> {
        let Some(id) = self
            .read(|w| find(w, &selector, true, true).filter(|id| enemy(w, Target::Monster(*id))))
        else {
            return Ok(false);
        };
        self.engage(Target::Monster(id))?;
        Ok(true)
    }

    fn cancel_auto_attack(&self) -> Result<()> {
        if let Ok(link) = self.connection() {
            link.client.disengage()
        }
        Ok(())
    }

    fn cancel_target(&self) -> Result<()> {
        if let Ok(link) = self.connection() {
            link.client.disengage();
            link.handle.set_target(None).map_err(|e| self.error(e))?;
        }
        Ok(())
    }

    fn can_use_skill(&self, index: i32) -> Result<bool> {
        Ok(self.skill_ready(index, false))
    }

    fn use_skill(&self, index: String, selector: Option<Value>, force: bool) -> Result<bool> {
        let Ok(index) = index.parse::<usize>() else {
            return Ok(false);
        };
        Ok(self.cast(index, selector.as_ref(), None, force)?.is_some())
    }

    fn get_skill_cooldown_remaining(&self, index: i32) -> Result<i32> {
        Ok(self
            .fight(|f| {
                let slot = *SLOTS.get(index as usize)?;
                Some(f.cooldown(slot, f.w.skills.active.get(slot)?))
            })
            .unwrap_or(0))
    }

    fn get_consumable_skill_item(&self) -> Result<Value> {
        Ok(optional(self.fight(|f| {
            let skill = f.w.skills.active.get(CONSUMABLE_SLOT)?;
            let ready =
                f.casting == 0 && f.potion_ready(skill) && f.w.skills.ready(CONSUMABLE_SLOT, f.now);
            Some(object([
                field("itemId", skill.item?.0),
                field("ready", ready),
            ]))
        })))
    }

    fn cast_consumable_on_monster(&self, selector: Value, expected_item_id: i32) -> Result<Value> {
        let Some((action, Target::Monster(id))) = self.cast(
            CONSUMABLE,
            Some(&selector),
            Some(ItemId(expected_item_id.into())),
            false,
        )?
        else {
            return Ok(Value::Null);
        };
        Ok(object([
            field("actionId", action),
            field("itemId", expected_item_id),
            field("monsterMapId", id.0),
        ]))
    }

    fn get_snapshot(&self, own: bool, target: bool, allies: bool, mask: i32) -> Result<Value> {
        Ok(optional(self.fight(|f| {
            (!f.w.skills.active.is_empty()).then(|| f.snapshot(own, target, allies, mask))
        })))
    }

    fn engage_monster(
        &self,
        cell: String,
        id: f64,
        first: bool,
        own: bool,
        target: bool,
        allies: bool,
        mask: i32,
    ) -> Result<Value> {
        let (here, current) = self.read(|w| (w.me().is_some_and(|p| p.cell == cell), w.target));
        if !here {
            return Ok(object([field("interrupted", true)]));
        }
        if (first || current != Some(Target::Monster(MonMapId(id as i64))))
            && !self.attack_monster(object([field("monsterMapId", id)]))?
        {
            return Ok(Value::Null);
        }
        self.get_snapshot(own, target, allies, mask)
    }
}
