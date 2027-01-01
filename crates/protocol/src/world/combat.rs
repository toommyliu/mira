use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Deserializer};

use super::{Checked, Events, Monster, World, WorldEvent};
use crate::{EntityId, MonMapId, flex};

pub use crate::encode::Target;

impl Target {
    pub(super) fn parse(info: &str) -> Option<Self> {
        let (kind, id) = info.split_once(':')?;
        let id = id.parse().ok()?;
        match kind {
            "m" => Some(Self::Monster(MonMapId(id))),
            "p" => Some(Self::Player(EntityId(id))),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Vitals {
    #[serde(rename = "intState", deserialize_with = "flex::opt_int")]
    pub state: Option<i32>,
    #[serde(rename = "intHP", deserialize_with = "flex::opt_int")]
    pub hp: Option<i64>,
    #[serde(rename = "intHPMax", deserialize_with = "flex::opt_int")]
    pub max_hp: Option<i64>,
    #[serde(rename = "intMP", deserialize_with = "flex::opt_int")]
    pub mp: Option<i64>,
    #[serde(rename = "intMPMax", deserialize_with = "flex::opt_int")]
    pub max_mp: Option<i64>,
}

impl Vitals {
    pub fn dead(&self) -> bool {
        self.state == Some(0) || self.hp.is_some_and(|hp| hp <= 0)
    }

    pub(super) fn merge(&mut self, patch: Self) {
        self.state = patch.state.or(self.state);
        self.hp = patch.hp.or(self.hp);
        self.max_hp = patch.max_hp.or(self.max_hp);
        self.mp = patch.mp.or(self.mp);
        self.max_mp = patch.max_mp.or(self.max_mp);
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CombatText(Text);

#[derive(Clone, PartialEq, Eq)]
enum Text {
    Inline([u8; 32], u8),
    Long(String),
}

impl CombatText {
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Text::Inline(bytes, len) => str::from_utf8(&bytes[..*len as usize]).unwrap(),
            Text::Long(s) => s,
        }
    }
}

impl fmt::Debug for CombatText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

impl Default for CombatText {
    fn default() -> Self {
        Self(Text::Inline([0; 32], 0))
    }
}

#[derive(Deserialize)]
struct Borrowed<'a>(#[serde(borrow)] Cow<'a, str>);

impl<'de> Deserialize<'de> for CombatText {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Some(Borrowed(s)) = Option::<Borrowed>::deserialize(d)? else {
            return Ok(Self::default());
        };
        let mut bytes = [0; 32];
        if s.len() > bytes.len() {
            return Ok(Self(Text::Long(s.into_owned())));
        }
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Ok(Self(Text::Inline(bytes, s.len() as u8)))
    }
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct Animation {
    #[serde(rename = "cInf", default, deserialize_with = "target")]
    pub caster: Option<Target>,
    #[serde(rename = "tInf", default)]
    pub targets: CombatText,
    #[serde(rename = "animStr", default)]
    pub animation: CombatText,
    #[serde(rename = "strFrame", default)]
    pub cell: CombatText,
    #[serde(default)]
    pub strl: CombatText,
    #[serde(default)]
    pub fx: CombatText,
}

fn target<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Target>, D::Error> {
    Ok(Option::<Borrowed>::deserialize(d)?.and_then(|s| Target::parse(&s.0)))
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ActionResult {
    #[serde(rename = "type", alias = "typ", default)]
    pub kind: CombatText,
    #[serde(default, deserialize_with = "flex::opt_int")]
    pub hp: Option<i64>,
    #[serde(default, deserialize_with = "flex::opt_int")]
    pub ct: Option<i64>,
    #[serde(rename = "actRef", default)]
    pub slot: CombatText,
    #[serde(rename = "cInf", default, deserialize_with = "target")]
    pub caster: Option<Target>,
    #[serde(rename = "tInf", default, deserialize_with = "target")]
    pub target: Option<Target>,
    #[serde(skip)]
    pub result: Option<i32>,
}

fn default_false<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(flex::opt_bool(d)?.unwrap_or_default())
}

#[derive(Debug, Deserialize)]
pub struct Aura {
    #[serde(rename = "nam")]
    pub name: CombatText,
    #[serde(rename = "t", default)]
    pub timing: Option<CombatText>,
    #[serde(rename = "dur", default, deserialize_with = "flex::opt_float")]
    pub seconds: Option<f64>,
    #[serde(rename = "val", default, deserialize_with = "flex::opt_float")]
    pub value: Option<f64>,
    #[serde(rename = "isNew", default, deserialize_with = "default_false")]
    pub is_new: bool,
    #[serde(default, deserialize_with = "flex::bool")]
    pub persist: bool,
    #[serde(default)]
    pub icon: CombatText,
    #[serde(rename = "cat", default)]
    pub category: CombatText,
    #[serde(rename = "desc", default)]
    pub description: CombatText,
    #[serde(rename = "stk", default, deserialize_with = "flex::opt_int")]
    stacks: Option<u32>,
    #[serde(skip)]
    pub received_ms: i64,
    #[serde(skip)]
    pub caster: Option<Target>,
}

impl Aura {
    pub fn stacks(&self) -> u32 {
        self.stacks.unwrap_or(1)
    }

    pub fn expires_ms(&self) -> Option<i64> {
        let seconds = self.seconds?;
        (self.timing.as_ref()?.as_str() == "s" && seconds > 0.0).then(|| {
            self.received_ms
                .saturating_add((seconds * 1000.0).round() as i64)
        })
    }
}

#[derive(Debug, Default)]
pub struct Auras {
    entries: Vec<Aura>,
    pub passives: Vec<Aura>,
}

impl Auras {
    pub fn active(&self, now_ms: i64) -> impl Iterator<Item = &Aura> {
        self.entries
            .iter()
            .filter(move |a| a.expires_ms().is_none_or(|end| now_ms < end))
    }

    pub fn hud(&self, now_ms: i64) -> impl Iterator<Item = (&Aura, Option<i64>)> {
        self.active(now_ms)
            .map(move |a| (a, a.expires_ms().map(|end| end.saturating_sub(now_ms))))
    }

    pub(super) fn clear_transient(&mut self) {
        self.entries.retain(|a| a.persist);
    }

    fn update(&mut self, cmd: &str, mut aura: Aura, now_ms: i64) {
        aura.received_ms = now_ms;
        let entries = if cmd == "aura+p" {
            &mut self.passives
        } else {
            &mut self.entries
        };
        let index = entries.iter().position(|a| a.name == aura.name);
        match (cmd, index) {
            ("aura+" | "aura++" | "aura+p", Some(i)) => entries[i] = aura,
            ("aura+" | "aura++" | "aura+p", None) => entries.push(aura),
            ("aura-", Some(i)) | ("aura--", Some(i)) => {
                if aura.stacks.is_some_and(|s| s > 0) {
                    let current = &mut entries[i];
                    current.stacks = aura.stacks;
                    current.seconds = aura.seconds.or(current.seconds);
                    if aura.timing.is_some() {
                        current.timing = aura.timing;
                    }
                    current.received_ms = now_ms;
                } else {
                    entries.remove(i);
                }
            }
            ("aura=", Some(i)) => entries[i].stacks = Some(aura.stacks().max(1)),
            _ => {}
        }
    }
}

fn decode<'a, T: Deserialize<'a>>(raw: &'a str, section: &'static str) -> Checked<T> {
    serde_json::from_str(raw).map_err(|_| section)
}

// The envelope already validated the JSON. Split only at top-level commas so each
// row can fail independently without allocating a JSON tree or a nesting stack.
fn members<'a>(raw: &'a str, mut visit: impl FnMut(&str, &'a str)) -> Checked {
    let object = raw.starts_with('{');
    if !object && !raw.starts_with('[') {
        return Err("collection");
    }
    let mut start = 1;
    let mut key = "";
    let mut depth = 0usize;
    let mut quoted = false;
    let mut bytes = raw.bytes().enumerate().skip(1);
    while let Some((i, b)) = bytes.next() {
        match b {
            b'\\' if quoted => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'[' | b'{' => depth += 1,
            b']' | b'}' if depth > 0 => depth -= 1,
            b':' if depth == 0 => {
                key = raw[start..i].trim();
                start = i + 1;
            }
            b',' | b']' | b'}' if depth == 0 => {
                let value = raw[start..i].trim();
                if value.is_empty() {
                    break;
                }
                if object {
                    let Borrowed(name) = decode(key, "key")?;
                    visit(&name, value);
                } else {
                    visit("", value);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    Ok(())
}

fn fields<'a, const N: usize>(
    raw: &'a str,
    keys: [&'static str; N],
) -> Checked<[Option<&'a str>; N]> {
    let mut fields = [None; N];
    if !raw.starts_with('{') {
        return Err("object");
    }
    members(raw, |name, value| {
        if let Some(i) = keys.iter().position(|key| *key == name) {
            fields[i] = (value != "null").then_some(value);
        }
    })?;
    Ok(fields)
}

fn each(
    raw: Option<&str>,
    section: &'static str,
    out: &mut Events,
    mut visit: impl FnMut(&str, &str, &mut Events) -> Checked,
) {
    let Some(raw) = raw else { return };
    let result = members(raw, |key, row| {
        if section != "msg" && !row.starts_with('{') {
            out.push(WorldEvent::Malformed(section));
        } else if let Err(field) = visit(key, row, out) {
            out.push(WorldEvent::Malformed(field));
        }
    });
    if result.is_err() {
        out.push(WorldEvent::Malformed(section));
    }
}

fn number<T: TryFrom<i64>>(raw: Option<&str>, key: &'static str) -> Checked<T> {
    flex::int(&mut serde_json::Deserializer::from_str(raw.ok_or(key)?)).map_err(|_| key)
}

fn entity(raw: Option<&str>) -> Option<Target> {
    Target::parse(&decode::<Borrowed>(raw?, "target").ok()?.0)
}

impl World {
    pub(super) fn monster_patch(
        &mut self,
        id: MonMapId,
        patch: Vitals,
        out: &mut Events,
    ) -> &mut Monster {
        let mon = self.room.monsters.entry(id).or_default();
        let alive = !mon.vitals.dead() && (mon.vitals.hp.is_some() || mon.vitals.state.is_some());
        mon.vitals.merge(patch);
        let dead = mon.vitals.dead();
        if dead || patch.state.is_some_and(|state| state != 2) {
            mon.auras.entries.clear();
        }
        if dead {
            if self.target == Some(Target::Monster(id)) {
                self.target = None;
            }
            if alive {
                self.room.kills = self.room.kills.saturating_add(1);
                out.push(WorldEvent::MonsterKilled(id));
            }
        }
        mon
    }

    pub(super) fn combat(&mut self, raw: &str, now_ms: i64, out: &mut Events) -> Checked {
        let [m, p, a, sara, sarsa, anims] = fields(raw, ["m", "p", "a", "sara", "sarsa", "anims"])?;
        each(m, "m", out, |key, row, out| {
            let id = MonMapId(key.parse().map_err(|_| "MonMapID")?);
            let team = self.room.pvp_team;
            let mon = self.monster_patch(id, decode(row, "m")?, out);
            if let Some(team) = team
                && let [Some(react)] = fields(row, ["react"])?
            {
                mon.update_reaction(team, &decode(react, "react")?);
            }
            Ok(())
        });
        each(p, "p", out, |name, row, _| {
            if name.is_empty() {
                return Err("username");
            }
            let patch = decode(row, "p")?;
            self.room.player_mut(name).vitals.merge(patch);
            Ok(())
        });
        each(a, "a", out, |_, row, out| self.aura(row, now_ms, out));
        each(sara, "sara", out, |_, row, out| {
            #[derive(Deserialize)]
            struct Single {
                #[serde(rename = "iRes", default, deserialize_with = "flex::opt_int")]
                result: Option<i32>,
                #[serde(rename = "actionResult")]
                action: ActionResult,
            }
            let Single { result, mut action } = decode(row, "sara")?;
            action.result = result;
            out.push(WorldEvent::Action(action));
            Ok(())
        });
        each(sarsa, "sarsa", out, |_, row, out| {
            self.skill_result(row, out)
        });
        each(anims, "anims", out, |_, row, out| {
            let animation: Animation = decode(row, "anims")?;
            let caster = animation.caster;
            out.push(WorldEvent::Animation(animation));
            let [msg] = fields(row, ["msg"])?;
            if let Some(msg) = msg {
                let message = |_: &str, row: &str, out: &mut Events| {
                    out.push(WorldEvent::CombatMessage {
                        caster,
                        text: decode(row, "msg")?,
                    });
                    Ok(())
                };
                if msg.starts_with('[') {
                    each(Some(msg), "msg", out, message);
                } else {
                    message("", msg, out)?;
                }
            }
            Ok(())
        });
        Ok(())
    }

    pub(super) fn skill_result(&mut self, raw: &str, out: &mut Events) -> Checked {
        let [caster, act_id, result, a] = fields(raw, ["cInf", "actID", "iRes", "a"])?;
        let caster = entity(caster).ok_or("cInf")?;
        let act_id = number(act_id, "actID")?;
        let result = number(result, "iRes")?;
        if matches!(caster, Target::Player(id) if self.uid == Some(id)) {
            self.skills.settle(act_id, result);
        }
        out.push(WorldEvent::SkillResult {
            caster,
            act_id,
            result,
        });
        each(a, "sars.a", out, |_, row, out| {
            let mut action: ActionResult = decode(row, "sars.a")?;
            action.caster = Some(caster);
            action.result = Some(result);
            out.push(WorldEvent::Action(action));
            Ok(())
        });
        Ok(())
    }

    pub(super) fn aura(&mut self, raw: &str, now_ms: i64, out: &mut Events) -> Checked {
        let [cmd, target, caster, multiple, single] =
            fields(raw, ["cmd", "tInf", "cInf", "auras", "aura"])?;
        let Borrowed(cmd) = decode(cmd.ok_or("cmd")?, "cmd")?;
        if cmd == "aura*" {
            return Ok(());
        }
        let caster = entity(caster);
        let auras = match entity(target).ok_or("tInf")? {
            Target::Monster(id) => self
                .room
                .monsters
                .get_mut(&id)
                .filter(|m| !m.vitals.dead())
                .map(|m| &mut m.auras),
            Target::Player(uid) if self.uid == Some(uid) => self.me_mut().map(|me| &mut me.auras),
            Target::Player(uid) => self
                .room
                .players
                .values_mut()
                .find(|p| p.uid == Some(uid))
                .map(|p| &mut p.auras),
        };
        let Some(auras) = auras else { return Ok(()) };
        let mut update = |_: &str, row: &str, _: &mut Events| {
            let mut aura: Aura = decode(row, "aura")?;
            aura.caster = caster;
            auras.update(&cmd, aura, now_ms);
            Ok(())
        };
        if let Some(row) = single {
            update("", row, out)?;
        } else {
            each(multiple, "auras", out, update);
        }
        Ok(())
    }
}
