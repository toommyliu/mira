use std::collections::BTreeSet;

use super::{
    Action, Branch, Check, CheckKind, Field, Filled, Input, Kind, Node, Program, Spec, Step, StepId,
};

pub(crate) const MARKER: &str =
    "// Made with Mira's script builder. Open it there to change the steps.";

const INDENT: &str = "  ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Problem {
    pub(crate) step: StepId,
    pub(crate) message: String,
}

struct Fault(String);

type Read<T> = Result<T, Fault>;

enum Emitted {
    Fails(String),
    Line(String),
}

enum Cond {
    Call(String),
    Test { yes: String, no: String },
}

impl Cond {
    fn when(self, negated: bool) -> String {
        match (self, negated) {
            (Cond::Call(call), false) => call,
            (Cond::Call(call), true) => format!("!({call})"),
            (Cond::Test { yes, .. }, false) => yes,
            (Cond::Test { no, .. }, true) => no,
        }
    }
}

fn literal(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

fn field<'a, K: Spec>(filled: &'a Filled<K>, key: &str) -> (&'static Field, &'a str) {
    filled
        .values()
        .find(|(field, _)| field.key == key)
        .map(|(field, value)| (field, value.trim()))
        .unwrap_or_else(|| panic!("{} has no field named {key}", filled.kind().label()))
}

fn text<K: Spec>(filled: &Filled<K>, key: &str) -> Read<String> {
    match field(filled, key) {
        (field, "") => Err(Fault(format!("{} is empty.", field.label))),
        (_, value) => Ok(literal(value)),
    }
}

fn maybe_text<K: Spec>(filled: &Filled<K>, key: &str) -> Option<String> {
    Some(field(filled, key).1)
        .filter(|value| !value.is_empty())
        .map(literal)
}

fn maybe_whole<K: Spec>(filled: &Filled<K>, key: &str) -> Read<Option<i64>> {
    let (field, value) = field(filled, key);
    let Input::Whole { min, max, .. } = field.input else {
        panic!("{} isn't a number", field.label);
    };
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<i64>()
        .ok()
        .filter(|number| (min..=max).contains(number))
        .map(Some)
        .ok_or_else(|| {
            Fault(format!(
                "{} needs a whole number from {min} to {max}.",
                field.label
            ))
        })
}

fn whole<K: Spec>(filled: &Filled<K>, key: &str) -> Read<i64> {
    maybe_whole(filled, key)?
        .ok_or_else(|| Fault(format!("{} is empty.", field(filled, key).0.label)))
}

fn flag<K: Spec>(filled: &Filled<K>, key: &str) -> bool {
    field(filled, key).1 == "true"
}

fn item_id(entry: &str) -> Option<u32> {
    entry.parse().ok().filter(|id| *id > 0)
}

fn item_query(entry: &str) -> String {
    match item_id(entry) {
        Some(id) => format!("{{ itemId: {id} }}"),
        None => literal(entry),
    }
}

fn item<K: Spec>(filled: &Filled<K>, key: &str) -> Read<String> {
    match field(filled, key) {
        (field, "") => Err(Fault(format!("{} is empty.", field.label))),
        (_, value) => Ok(item_query(value)),
    }
}

fn entries(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
}

fn items<K: Spec>(filled: &Filled<K>, key: &str) -> Read<String> {
    let (field, value) = field(filled, key);
    let listed: Vec<String> = entries(value).map(item_query).collect();
    if listed.is_empty() {
        return Err(Fault(format!("{} is empty.", field.label)));
    }
    Ok(format!("[{}]", listed.join(", ")))
}

fn quests(filled: &Action) -> Read<String> {
    let (field, value) = field(filled, "quests");
    let unreadable = || {
        Fault(format!(
            "{} takes quest IDs such as 2857. Add a reward's item ID after a colon, such as 6552:45230.",
            field.label
        ))
    };
    let listed = entries(value)
        .map(|entry| {
            let (quest, reward) = match entry.split_once(':') {
                Some((quest, reward)) => (quest.trim(), Some(reward.trim())),
                None => (entry, None),
            };
            let quest = item_id(quest).ok_or_else(unreadable)?;
            match reward {
                None => Ok(quest.to_string()),
                Some(reward) => {
                    let reward = item_id(reward).ok_or_else(unreadable)?;
                    Ok(format!("{{ questId: {quest}, rewardItemId: {reward} }}"))
                }
            }
        })
        .collect::<Read<Vec<String>>>()?;
    if listed.is_empty() {
        return Err(Fault(format!("{} is empty.", field.label)));
    }
    Ok(format!("[{}]", listed.join(", ")))
}

fn object<const N: usize>(entries: [(&str, Option<String>); N]) -> Option<String> {
    let entries: Vec<String> = entries
        .into_iter()
        .filter_map(|(key, value)| Some(format!("{key}: {}", value?)))
        .collect();
    (!entries.is_empty()).then(|| format!("{{ {} }}", entries.join(", ")))
}

fn fails(call: String) -> Emitted {
    Emitted::Fails(format!("!({call})"))
}

fn does(call: String) -> Emitted {
    Emitted::Line(format!("{call};"))
}

const TEMPORARY: &str = "{ temporary: true }";

struct Writer<'a> {
    program: &'a Program,
    body: String,
    depth: usize,
    loops: usize,
    number: usize,
    imports: BTreeSet<&'static str>,
    reports: bool,
    problems: Vec<Problem>,
}

impl<'a> Writer<'a> {
    fn new(program: &'a Program) -> Self {
        Self {
            program,
            body: String::new(),
            depth: 1,
            loops: 0,
            number: 0,
            imports: BTreeSet::new(),
            reports: false,
            problems: Vec::new(),
        }
    }

    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.body.push_str(INDENT);
        }
        self.body.push_str(text);
        self.body.push('\n');
    }

    fn call<const N: usize>(
        &mut self,
        path: &'static str,
        arguments: [Option<String>; N],
    ) -> String {
        let name = path.split('.').next().expect("a path names its module");
        self.imports.insert(name);
        let arguments: Vec<String> = arguments.into_iter().flatten().collect();
        format!("yield* {path}({})", arguments.join(", "))
    }

    fn profile(&self) -> Option<String> {
        Some(self.program.profile.trim())
            .filter(|profile| !profile.is_empty())
            .map(literal)
    }

    fn action(&mut self, action: &Action) -> Read<Emitted> {
        Ok(match action.kind() {
            Kind::Kill => {
                let options = object([("profile", self.profile())]);
                fails(self.call("Combat.kill", [Some(text(action, "monster")?), options]))
            }
            Kind::KillFor => {
                let monster = text(action, "monster")?;
                let (key, query) = match field(action, "item") {
                    (field, "") => return Err(Fault(format!("{} is empty.", field.label))),
                    (_, value) => match item_id(value) {
                        Some(id) => ("itemId", id.to_string()),
                        None => ("name", literal(value)),
                    },
                };
                let quantity = whole(action, "quantity")?.to_string();
                let wanted = object([(key, Some(query)), ("quantity", Some(quantity))]);
                let stay = (field(action, "where").1 == "cell").then(|| "true".to_owned());
                let options = object([("stayInCell", stay), ("profile", self.profile())]);
                fails(self.call("Combat.farm", [Some(monster), wanted, options]))
            }
            Kind::Hunt => {
                let hunt = self.call("Combat.hunt", [Some(text(action, "monster")?)]);
                Emitted::Fails(format!("({hunt}) === null"))
            }
            Kind::Attack => fails(self.call("Combat.attack", [Some(text(action, "monster")?)])),
            Kind::UseSkill => {
                let wait = flag(action, "wait").then(|| "true".to_owned());
                let options = object([("waitUntilReady", wait)]);
                let skill = field(action, "skill").1.to_owned();
                fails(self.call("Combat.useSkill", [Some(skill), options]))
            }
            Kind::Rest => {
                let full = flag(action, "full").then(|| "true".to_owned());
                fails(self.call("Player.rest", [object([("untilFull", full)])]))
            }
            Kind::ExitCombat => fails(self.call("Combat.exit", [])),
            Kind::JoinMap => {
                let options = object([
                    ("cell", maybe_text(action, "cell")),
                    ("pad", maybe_text(action, "pad")),
                ]);
                fails(self.call("Player.joinMap", [Some(text(action, "map")?), options]))
            }
            Kind::JumpToCell => {
                let options = object([("pad", maybe_text(action, "pad"))]);
                fails(self.call("Player.jumpToCell", [Some(text(action, "cell")?), options]))
            }
            Kind::WalkTo => {
                let (x, y) = (whole(action, "x")?, whole(action, "y")?);
                fails(self.call("Player.walkTo", [Some(x.to_string()), Some(y.to_string())]))
            }
            Kind::GoToPlayer => {
                fails(self.call("Player.goToPlayer", [Some(text(action, "player")?)]))
            }
            Kind::SetSpawn => fails(self.call("World.setSpawnPoint", [])),
            Kind::MapItem => {
                let id = whole(action, "item")?.to_string();
                fails(self.call("World.getMapItem", [Some(id)]))
            }
            Kind::Equip => fails(self.call("Inventory.equip", [Some(item(action, "item")?)])),
            Kind::Unequip => fails(self.call("Inventory.unequip", [Some(item(action, "item")?)])),
            Kind::UseItem => fails(self.call("Inventory.use", [Some(item(action, "item")?)])),
            Kind::EquipOutfit => {
                fails(self.call("Player.outfits.equip", [Some(text(action, "outfit")?)]))
            }
            Kind::PickUp => fails(self.call("Drops.accept", [Some(item(action, "item")?)])),
            Kind::RejectDrop => fails(self.call("Drops.reject", [Some(item(action, "item")?)])),
            Kind::Deposit => {
                let moved = self.call("Bank.depositBatch", [Some(items(action, "items")?)]);
                Emitted::Fails(format!("({moved}).includes(false)"))
            }
            Kind::Withdraw => {
                let moved = self.call("Bank.withdrawBatch", [Some(items(action, "items")?)]);
                Emitted::Fails(format!("({moved}).includes(false)"))
            }
            Kind::SwapBank => {
                let (out, back) = (item(action, "out")?, item(action, "in")?);
                fails(self.call("Bank.swap", [Some(out), Some(back)]))
            }
            Kind::Buy => {
                let shop = whole(action, "shop")?.to_string();
                let wanted = item(action, "item")?;
                let quantity = Some(whole(action, "quantity")?)
                    .filter(|quantity| *quantity != 1)
                    .map(|quantity| quantity.to_string());
                let load = self.call("Shops.load", [Some(shop)]);
                let buy = self.call(
                    "Shops.buy",
                    [Some(wanted), object([("quantity", quantity)])],
                );
                Emitted::Fails(format!("!({load}) || !({buy})"))
            }
            Kind::Sell => {
                let quantity =
                    maybe_whole(action, "quantity")?.map(|quantity| quantity.to_string());
                let options = object([("quantity", quantity)]);
                fails(self.call("Shops.sell", [Some(item(action, "item")?), options]))
            }
            Kind::AcceptQuest => {
                let quest = whole(action, "quest")?.to_string();
                fails(self.call("Quests.accept", [Some(quest)]))
            }
            Kind::CompleteQuest => {
                let quest = whole(action, "quest")?.to_string();
                let reward = maybe_whole(action, "reward")?.map(|reward| reward.to_string());
                let all = (field(action, "turnIns").1 == "max").then(|| literal("max"));
                let options = object([("rewardItemId", reward), ("turnIns", all)]);
                fails(self.call("Quests.complete", [Some(quest), options]))
            }
            Kind::AutoDrops => does(self.call(
                "Drops.register",
                [Some(items(action, "items")?), Some(TEMPORARY.into())],
            )),
            Kind::AutoQuests => does(self.call(
                "Quests.register",
                [Some(quests(action)?), Some(TEMPORARY.into())],
            )),
            Kind::AutoBoosts => does(self.call(
                "Player.boosts.register",
                [Some(items(action, "items")?), Some(TEMPORARY.into())],
            )),
            Kind::DropRule => {
                let rule = object([(
                    field(action, "rule").1,
                    Some(flag(action, "on").to_string()),
                )]);
                does(self.call("Drops.configure", [rule, Some(TEMPORARY.into())]))
            }
            Kind::GameOption => {
                let option = object([(
                    field(action, "option").1,
                    Some(flag(action, "on").to_string()),
                )]);
                does(self.call("Settings.update", [option, Some(TEMPORARY.into())]))
            }
            Kind::Delay => {
                let millis = whole(action, "ms")?.to_string();
                does(self.call("Script.sleep", [Some(millis)]))
            }
            Kind::LeaveLoop if self.loops == 0 => {
                return Err(Fault("Leave loop only works inside a repeat.".into()));
            }
            Kind::LeaveLoop => Emitted::Line("break;".into()),
            Kind::Stop => match field(action, "then").1 {
                "logout" => does(self.call("Script.exit", [Some("{ logout: true }".into())])),
                "close" => does(self.call("Script.exit", [Some("{ closeTab: true }".into())])),
                _ => Emitted::Line("return;".into()),
            },
            Kind::Log => Emitted::Line(format!("console.log({});", text(action, "message")?)),
            Kind::Beep => {
                let times = Some(whole(action, "times")?)
                    .filter(|times| *times != 1)
                    .map(|times| times.to_string());
                does(self.call("Script.beep", [times]))
            }
            Kind::Packet => {
                let (_, packet) = field(action, "packet");
                if !packet.starts_with("%xt%zm%") || !packet.ends_with('%') || packet.len() < 9 {
                    return Err(Fault(
                        "Packet needs the whole client packet, from %xt%zm% to the closing %."
                            .into(),
                    ));
                }
                fails(self.call("Packets.sendToServer", [Some(literal(packet))]))
            }
            Kind::Note => Emitted::Line(format!("// {}", one_line(action, "text")?)),
        })
    }

    fn check(&mut self, check: &Check) -> Read<String> {
        let test = &check.test;
        let stock = |writer: &mut Self, path: &'static str| -> Read<Cond> {
            let quantity = Some(whole(test, "quantity")?)
                .filter(|quantity| *quantity != 1)
                .map(|quantity| quantity.to_string());
            Ok(Cond::Call(
                writer.call(path, [Some(item(test, "item")?), quantity]),
            ))
        };
        let quest = |writer: &mut Self, path: &'static str| -> Read<Cond> {
            Ok(Cond::Call(
                writer.call(path, [Some(whole(test, "quest")?.to_string())]),
            ))
        };
        let compare = |read: String, yes: &str, no: &str, limit: String| Cond::Test {
            yes: format!("({read}) {yes} {limit}"),
            no: format!("({read}) {no} {limit}"),
        };
        let vital = |writer: &mut Self, now: &'static str, most: &'static str| -> Read<Cond> {
            let percent = whole(test, "percent")?;
            let (yes, no) = match field(test, "is").1 {
                "atLeast" => (">=", "<"),
                _ => ("<=", ">"),
            };
            let now = writer.call(now, []);
            let most = writer.call(most, []);
            Ok(Cond::Test {
                yes: format!("({now}) * 100 {yes} {percent} * ({most})"),
                no: format!("({now}) * 100 {no} {percent} * ({most})"),
            })
        };
        let cond = match test.kind() {
            CheckKind::HasItem => stock(self, "Inventory.contains")?,
            CheckKind::HasTempItem => stock(self, "TempInventory.contains")?,
            CheckKind::BankHas => stock(self, "Bank.contains")?,
            CheckKind::OwnsItem => stock(self, "Items.contains")?,
            CheckKind::DropWaiting => {
                Cond::Call(self.call("Drops.contains", [Some(item(test, "item")?)]))
            }
            CheckKind::Equipped => {
                Cond::Call(self.call("Inventory.isEquipped", [Some(item(test, "item")?)]))
            }
            CheckKind::QuestInProgress => quest(self, "Quests.isInProgress")?,
            CheckKind::QuestCanComplete => quest(self, "Quests.canComplete")?,
            CheckKind::QuestCompleted => quest(self, "Quests.hasCompleted")?,
            CheckKind::InMap => {
                let map = match field(test, "map") {
                    (field, "") => return Err(Fault(format!("{} is empty.", field.label))),
                    (_, map) => literal(&map.to_lowercase()),
                };
                compare(self.call("Player.getMap", []), "===", "!==", map)
            }
            CheckKind::InCell => {
                let cell = text(test, "cell")?;
                compare(self.call("Player.getCell", []), "===", "!==", cell)
            }
            CheckKind::Hp => vital(self, "Player.getHp", "Player.getMaxHp")?,
            CheckKind::Mp => vital(self, "Player.getMp", "Player.getMaxMp")?,
            CheckKind::Gold => {
                let amount = whole(test, "amount")?.to_string();
                compare(self.call("Player.getGold", []), ">=", "<", amount)
            }
            CheckKind::Level => {
                let level = whole(test, "level")?.to_string();
                compare(self.call("Player.getLevel", []), ">=", "<", level)
            }
            CheckKind::MonsterAlive => {
                Cond::Call(self.call("World.isMonsterAvailable", [Some(text(test, "monster")?)]))
            }
            CheckKind::PlayerHere => {
                let player = text(test, "player")?;
                compare(
                    self.call("Players.get", [Some(player)]),
                    "!==",
                    "===",
                    "null".into(),
                )
            }
            CheckKind::HasAura => {
                Cond::Call(self.call("Player.hasAura", [Some(text(test, "aura")?)]))
            }
            CheckKind::HasTarget => Cond::Call(self.call("Combat.hasTarget", [])),
            CheckKind::Alive => Cond::Call(self.call("Player.isAlive", [])),
            CheckKind::InCombat => compare(
                self.call("Player.getState", []),
                "===",
                "!==",
                literal("combat"),
            ),
            CheckKind::Member => Cond::Call(self.call("Player.isMember", [])),
            CheckKind::BagSpace => {
                let slots = whole(test, "slots")?.to_string();
                compare(
                    self.call("Inventory.getAvailableSlots", []),
                    ">=",
                    "<",
                    slots,
                )
            }
            CheckKind::SkillReady => {
                let skill = field(test, "skill").1.to_owned();
                Cond::Call(self.call("Combat.canUseSkill", [Some(skill)]))
            }
            CheckKind::FactionRank => {
                let rank = whole(test, "rank")?.to_string();
                Cond::Call(self.call(
                    "Player.factions.hasRank",
                    [Some(text(test, "faction")?), Some(rank)],
                ))
            }
        };
        Ok(cond.when(check.negated))
    }

    fn report(&mut self, step: &Step, number: usize, condition: &str) {
        self.reports = true;
        self.line(&format!(
            "if ({condition}) failed({number}, {});",
            literal(&step.call().text())
        ));
    }

    fn block(&mut self, steps: &[Step], looping: bool) {
        self.depth += 1;
        self.loops += usize::from(looping);
        self.steps(steps);
        self.loops -= usize::from(looping);
        self.depth -= 1;
    }

    fn steps(&mut self, steps: &[Step]) {
        for step in steps {
            self.number += 1;
            let number = self.number;
            if step.skipped {
                self.number += descendants(step);
                continue;
            }
            if let Err(Fault(message)) = self.step(step, number) {
                self.problems.push(Problem {
                    step: step.id,
                    message,
                });
                self.number = number + descendants(step);
            }
        }
    }

    fn step(&mut self, step: &Step, number: usize) -> Read<()> {
        match &step.node {
            Node::Do(action) => match self.action(action)? {
                Emitted::Fails(condition) => self.report(step, number, &condition),
                Emitted::Line(line) => self.line(&line),
            },
            Node::If {
                when,
                then,
                otherwise,
            } => {
                let condition = self.check(when)?;
                self.line(&format!("if ({condition}) {{"));
                self.block(then, false);
                if let Some(otherwise) = otherwise {
                    self.line("} else {");
                    self.block(otherwise, false);
                }
                self.line("}");
            }
            Node::While { when, body } => {
                let condition = self.check(when)?;
                idle(body)?;
                self.line(&format!("while ({condition}) {{"));
                self.block(body, true);
                self.line("}");
            }
            Node::Repeat { times, body } => {
                let times = rounds(times)?;
                self.line(&format!(
                    "for (let round = 0; round < {times}; round += 1) {{"
                ));
                self.block(body, true);
                self.line("}");
            }
            Node::Forever { body } => {
                idle(body)?;
                self.line("while (true) {");
                self.block(body, true);
                self.line("}");
            }
            Node::Wait { until, timeout } => {
                let condition = self.check(until)?;
                self.imports.insert("Wait");
                let waiting = format!("function* () {{ return {condition}; }}");
                match patience(timeout)? {
                    None => self.line(&format!("yield* Wait.until({waiting});")),
                    Some(seconds) => {
                        let unit = if seconds == 1 { "second" } else { "seconds" };
                        self.report(
                            step,
                            number,
                            &format!(
                                "!(yield* Wait.until({waiting}, {{ timeout: \"{seconds} {unit}\" }}))"
                            ),
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

fn rounds(times: &str) -> Read<u32> {
    times
        .trim()
        .parse()
        .ok()
        .filter(|times| *times > 0)
        .ok_or_else(|| Fault("Times needs a whole number of 1 or more.".into()))
}

fn patience(timeout: &str) -> Read<Option<u32>> {
    match timeout.trim() {
        "" => Ok(None),
        seconds => seconds
            .parse()
            .ok()
            .filter(|seconds| (1..=86_400).contains(seconds))
            .map(Some)
            .ok_or_else(|| {
                Fault("Give up after needs a whole number of seconds from 1 to 86400.".into())
            }),
    }
}

fn one_line(action: &Action, key: &str) -> Read<String> {
    match field(action, key) {
        (field, "") => Err(Fault(format!("{} is empty.", field.label))),
        (_, value) => Ok(value.replace(['\n', '\r', '\u{2028}', '\u{2029}'], " ")),
    }
}

fn idle(body: &[Step]) -> Read<()> {
    if body.iter().all(|step| step.skipped) {
        return Err(Fault(
            "A repeat with no steps inside never lets the game run. Add a step to it.".into(),
        ));
    }
    Ok(())
}

fn descendants(step: &Step) -> usize {
    [Branch::Main, Branch::Otherwise]
        .into_iter()
        .filter_map(|branch| step.node.list(branch))
        .flatten()
        .map(|child| 1 + descendants(child))
        .sum()
}

pub(crate) fn missing(step: &Step) -> Option<String> {
    let program = Program::default();
    let mut writer = Writer {
        loops: 1,
        ..Writer::new(&program)
    };
    let read = match &step.node {
        Node::Do(action) => writer.action(action).map(drop),
        Node::If { when, .. } | Node::While { when, .. } => writer.check(when).map(drop),
        Node::Repeat { times, .. } => rounds(times).map(drop),
        Node::Forever { .. } => Ok(()),
        Node::Wait { until, timeout } => writer
            .check(until)
            .and_then(|_| patience(timeout))
            .map(drop),
    };
    read.err().map(|Fault(message)| message)
}

pub(crate) fn compile(program: &Program) -> Result<String, Vec<Problem>> {
    let mut writer = Writer::new(program);
    writer.steps(&program.steps);
    if !writer.problems.is_empty() {
        return Err(writer.problems);
    }
    let mut script = opening(program, &writer.imports);
    script.push_str(&writer.body);
    script.push_str("}\n");
    if writer.reports {
        script.push_str(if program.stop_on_failure {
            "\nfunction failed(step: number, what: string): never {\n  throw new Error(`Step ${step} failed: ${what}`);\n}\n"
        } else {
            "\nfunction failed(step: number, what: string) {\n  console.warn(`Step ${step} failed: ${what}`);\n}\n"
        });
    }
    Ok(script)
}

pub(crate) fn unfinished(program: &Program, problems: usize) -> String {
    let steps = match problems {
        1 => "1 step isn't".to_owned(),
        problems => format!("{problems} steps aren't"),
    };
    let message = format!("{steps} finished. Open this script in the script builder to finish it.");
    format!(
        "{}{INDENT}throw new Error({});\n}}\n",
        opening(program, &BTreeSet::new()),
        literal(&message)
    )
}

fn opening(program: &Program, imports: &BTreeSet<&'static str>) -> String {
    let imports: Vec<&str> = imports.iter().copied().chain(["type Meta"]).collect();
    let mut script = format!(
        "{MARKER}\nimport {{ {} }} from \"mira\";\n\nexport const meta = {{\n",
        imports.join(", ")
    );
    for (key, value) in [
        ("name", program.name.trim()),
        ("description", program.description.trim()),
    ] {
        if !value.is_empty() {
            script.push_str(&format!("{INDENT}{key}: {},\n", literal(value)));
        }
    }
    script.push_str("} satisfies Meta;\n\nexport default function* () {\n");
    script
}
