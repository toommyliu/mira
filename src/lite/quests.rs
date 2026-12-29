use super::{ProtocolBackend, Result, field, ids, list, object, optional};
use crate::{
    bridge::{GameAction, QuestsBackend, Value},
    domain::quests::{Cadence, QuestStatus, RewardKind, TurnInResult},
};
use mira_protocol::{
    ItemId, QuestId, World,
    world::{Item, Quest},
};

pub(super) fn held(w: &World, id: ItemId) -> Option<&Item> {
    w.inventory
        .temp
        .iter()
        .chain(&w.inventory.items)
        .find(|item| item.id == id)
}

pub(super) fn held_turn_ins(w: &World, requirements: &[Item]) -> i32 {
    let mut count = 250;
    for need in requirements {
        let Some(item) = held(w, need.id).filter(|i| !i.equipped) else {
            return 0;
        };
        count = count.min(item.qty.checked_div(need.qty).unwrap_or(0));
    }
    count as i32
}

fn maximum(w: &World, q: &Quest) -> i32 {
    let count = held_turn_ins(w, &q.turn_in);
    if q.once || !q.field.is_empty() || q.turn_in.is_empty() {
        count.min(1)
    } else {
        count
    }
}

fn reached(w: &World, q: &Quest) -> Option<u32> {
    w.progress.value(u32::try_from(q.slot).ok()?)
}

fn completed(w: &World, q: &Quest) -> bool {
    q.value > 0 && reached(w, q).is_some_and(|value| value >= q.value as u32)
}

fn waiting(w: &World, q: &Quest) -> bool {
    !q.field.is_empty() && w.progress.achievement(&q.field, q.index as u32)
}

fn eligible(w: &World, q: &Quest) -> bool {
    let Some(me) = w.me() else { return false };
    let stage = reached(w, q).unwrap_or_default() as i32;
    !(q.once && (q.slot < 0 || stage >= q.value)
        || q.slot >= 0 && stage < q.value.saturating_sub(1)
        || waiting(w, q)
        || q.member && w.member_days < 0
        || q.staff && w.access_level < 40
        || q.guild && me.guild.is_none()
        || q.meta.contains("EmailConfirm") && w.activation < 5
        || q.level > me.level
        || q.class
            .is_some_and(|id| w.inventory.item(id).is_none_or(|i| i.qty < q.required_cp))
        || q.faction.is_some_and(|id| {
            id.0 > 1
                && !w
                    .inventory
                    .factions
                    .iter()
                    .any(|f| f.id == id && f.rep >= q.required_rep)
        })
        || q.required
            .iter()
            .any(|need| held(w, need.id).is_none_or(|i| i.qty < need.qty)))
}

fn rewards(q: &Quest) -> impl Iterator<Item = (RewardKind, &Item)> {
    let r = &q.rewards;
    [
        (RewardKind::Guaranteed, &r.guaranteed),
        (RewardKind::Choice, &r.chosen),
        (RewardKind::Roll, &r.rolled),
        (RewardKind::Random, &r.random),
    ]
    .into_iter()
    .flat_map(|(kind, group)| group.iter().map(move |item| (kind, item)))
}

fn row(w: &World, q: &Quest) -> Value {
    let status = if w.accepted_quests.contains(&q.id) {
        QuestStatus::InProgress
    } else if q.once && completed(w, q) {
        QuestStatus::Done
    } else if waiting(w, q) {
        QuestStatus::WaitingForReset
    } else if eligible(w, q) {
        QuestStatus::Available
    } else {
        QuestStatus::Locked
    };
    let cadence = match q.field.as_str() {
        "" => Cadence::None,
        "im0" => Cadence::Monthly,
        "iw0" => Cadence::Weekly,
        _ => Cadence::Daily,
    };
    let recorded = q.slot >= 0 && q.value > 0;
    let requirements = list(q.turn_in.iter().map(|i| {
        object([
            field("itemId", i.id.0),
            field("name", i.name.clone()),
            field("quantity", i.qty),
        ])
    }));
    let rewards = list(rewards(q).map(|(kind, i)| {
        let chance = if kind == RewardKind::Random {
            100. / q.rewards.random.len() as f64
        } else {
            q.rewards
                .entries
                .iter()
                .find(|r| r.id == i.id && r.qty == i.qty)
                .map_or(100., |r| r.rate)
        };
        object([
            field("itemId", i.id.0),
            field("name", i.name.clone()),
            field("quantity", i.qty),
            field("maxStack", i.max_stack),
            field("kind", kind.label()),
            field("dropChance", chance),
        ])
    }));
    object([
        field("id", q.id.0),
        field("name", q.name.clone()),
        field("status", status.label()),
        field("cadence", cadence.label()),
        field("once", q.once),
        field("slot", optional(recorded.then_some(q.slot))),
        field("value", optional(recorded.then_some(q.value))),
        field("requirements", requirements),
        field("rewards", rewards),
    ])
}

impl ProtocolBackend<'_> {
    fn turn_in(&self, id: i32, requested: Option<i32>, reward: i32) -> Result<TurnInResult> {
        let id = QuestId(id.into());
        let choice = ItemId(reward.into());
        let submission = self.read(|w| {
            let Some(q) = w
                .quests
                .get(&id)
                .filter(|_| w.accepted_quests.contains(&id))
            else {
                return Err(TurnInResult::Ineligible);
            };
            let max = maximum(w, q);
            let times = requested.unwrap_or(max);
            if !(1..=max).contains(&times) {
                return Err(TurnInResult::Ineligible);
            }
            let reward = if q.rewards.chosen.is_empty() {
                None
            } else if q.rewards.chosen.iter().any(|i| i.id == choice) {
                Some(choice)
            } else {
                return Err(TurnInResult::Blocked);
            };
            Ok((times as u32, reward))
        });
        let (times, reward) = match submission {
            Err(status) => return Ok(status),
            Ok(values) => values,
        };
        let sent = self.send_action(GameAction::TryQuestComplete, async move |h| {
            h.complete_quest(id, reward, false, times).await
        })?;
        Ok(if sent {
            TurnInResult::Sent
        } else {
            TurnInResult::Blocked
        })
    }
}

impl QuestsBackend for ProtocolBackend<'_> {
    fn get(&self, id: i32) -> Result<Value> {
        Ok(self.read(|w| optional(w.quests.get(&QuestId(id.into())).map(|q| row(w, q)))))
    }

    fn get_loaded(&self) -> Result<Value> {
        Ok(self.read(|w| list(w.quests.values().map(|q| row(w, q)))))
    }

    fn get_accepted(&self) -> Result<Value> {
        Ok(self.read(|w| {
            list(
                w.accepted_quests
                    .iter()
                    .filter_map(|id| w.quests.get(id))
                    .map(|q| row(w, q)),
            )
        }))
    }

    fn get_presence(&self, quests: Value) -> Result<Value> {
        Ok(self.read(|w| list(ids(&quests).map(|id| w.quests.contains_key(&QuestId(id)).into()))))
    }

    fn get_history(&self, id: i32) -> Result<Value> {
        Ok(self.read(|w| {
            optional(w.quests.get(&QuestId(id.into())).map(|q| {
                object([
                    field("completed", completed(w, q)),
                    field("onCooldown", waiting(w, q)),
                ])
            }))
        }))
    }

    fn get_drop_names(
        &self,
        quests: Value,
        include_rewards: bool,
        include_requirements: bool,
    ) -> Result<Value> {
        Ok(self.read(|w| {
            let mut names = Vec::new();
            for q in ids(&quests).filter_map(|id| w.quests.get(&QuestId(id))) {
                if include_rewards {
                    names.extend(rewards(q).map(|(_, i)| Value::String(i.name.clone())));
                }
                if include_requirements {
                    names.extend(q.turn_in.iter().map(|i| Value::String(i.name.clone())));
                }
            }
            Value::List(names)
        }))
    }

    fn get_eligibility(&self, quests: Value) -> Result<Value> {
        Ok(self.read(|w| {
            if w.me().is_none() {
                return Value::List(vec![]);
            }
            list(ids(&quests).map(QuestId).filter_map(|id| {
                let action = match w.quests.get(&id) {
                    None => "load",
                    Some(q) if w.accepted_quests.contains(&id) => {
                        return (maximum(w, q) > 0).then(|| {
                            object([
                                field("id", id.0),
                                field("action", "complete"),
                                field("needsChoice", !q.rewards.chosen.is_empty()),
                            ])
                        });
                    }
                    Some(q) if eligible(w, q) => "accept",
                    _ => return None,
                };
                Some(object([field("id", id.0), field("action", action)]))
            }))
        }))
    }

    fn is_in_progress(&self, id: i32) -> Result<bool> {
        Ok(self.read(|w| w.accepted_quests.contains(&QuestId(id.into()))))
    }

    fn is_available(&self, id: i32) -> Result<bool> {
        Ok(self.read(|w| {
            w.quests
                .get(&QuestId(id.into()))
                .is_some_and(|q| eligible(w, q))
        }))
    }

    fn get_max_turn_ins(&self, id: i32) -> Result<i32> {
        Ok(self.read(|w| {
            w.quests
                .get(&QuestId(id.into()))
                .map_or(0, |q| maximum(w, q))
        }))
    }

    fn can_complete(&self, id: i32) -> Result<bool> {
        let id = QuestId(id.into());
        Ok(self.read(|w| {
            w.accepted_quests.contains(&id) && w.quests.get(&id).is_some_and(|q| maximum(w, q) > 0)
        }))
    }

    fn accept(&self, id: i32) -> Result<bool> {
        let id = QuestId(id.into());
        if !self.read(|w| {
            !w.accepted_quests.contains(&id) && w.quests.get(&id).is_some_and(|q| eligible(w, q))
        }) {
            return Ok(false);
        }
        self.send_action(GameAction::AcceptQuest, async move |h| {
            h.accept_quest(id).await
        })
    }

    fn complete(&self, id: i32, times: i32, reward: i32) -> Result<bool> {
        Ok(self.turn_in(id, Some(times), reward)? == TurnInResult::Sent)
    }

    fn complete_max(&self, id: i32, reward: i32) -> Result<Option<String>> {
        Ok(Some(self.turn_in(id, None, reward)?.label().into()))
    }

    fn abandon(&self, id: i32) -> Result<bool> {
        self.connection()?
            .handle
            .abandon_quest(QuestId(id.into()))
            .map_err(|e| self.error(e))
    }

    fn fake_complete(&self, id: i32) -> Result<bool> {
        let Some((slot, value, done)) = self.read(|w| {
            let q = w.quests.get(&QuestId(id.into()))?;
            let current = reached(w, q)?;
            (1..=35)
                .contains(&q.value)
                .then_some((q.slot, q.value, current >= q.value as u32))
        }) else {
            return Ok(false);
        };
        if !done {
            let update = serde_json::json!({
                "cmd": "updateQuest",
                "iIndex": slot,
                "iValue": value,
            });
            let packet =
                serde_json::json!({ "t": "xt", "b": { "r": -1, "o": update } }).to_string();
            self.connection()?
                .handle
                .inject_client_packet(&packet)
                .map_err(|e| self.error(e))?;
        }
        Ok(true)
    }

    fn load(&self, quests: String, _silent: bool) -> Result<Option<String>> {
        let link = self.connection()?;
        let now = self.session.now();
        if link
            .client
            .last_load
            .get()
            .is_some_and(|last| now.saturating_sub(last) < 1500)
        {
            return Ok(Some("wait".into()));
        }
        let ids: Vec<_> = quests
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
            .filter(|&id| id > 0)
            .map(QuestId)
            .collect();
        self.send(async move |h| h.load_quests(&ids).await)?;
        link.client.last_load.set(Some(now));
        Ok(Some("sent".into()))
    }
}
