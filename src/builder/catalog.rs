use serde::{Deserialize, Serialize};

use super::{Action, Check, Filled, Node, Spec, Step};

const MAX_ID: i64 = 9_999_999;
const MAX_QUANTITY: i64 = 999_999;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Live {
    Map,
    Cell,
    Pad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) value: &'static str,
    pub(crate) label: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    Text {
        hint: &'static str,
    },
    Whole {
        min: i64,
        max: i64,
        hint: &'static str,
    },
    Choice(&'static [Choice]),
    Flag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Field {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) input: Input,
    pub(crate) initial: &'static str,
    pub(crate) live: Option<Live>,
}

impl Field {
    const fn live(mut self, live: Live) -> Self {
        self.live = Some(live);
        self
    }

    pub(crate) fn choice_label(&self, value: &str) -> &'static str {
        match self.input {
            Input::Choice(choices) => choices
                .iter()
                .find(|choice| choice.value == value)
                .map_or("", |choice| choice.label),
            _ => "",
        }
    }
}

const fn text(key: &'static str, label: &'static str, hint: &'static str) -> Field {
    Field {
        key,
        label,
        input: Input::Text { hint },
        initial: "",
        live: None,
    }
}

const fn whole(
    key: &'static str,
    label: &'static str,
    (min, max): (i64, i64),
    initial: &'static str,
    hint: &'static str,
) -> Field {
    Field {
        key,
        label,
        input: Input::Whole { min, max, hint },
        initial,
        live: None,
    }
}

const fn flag(key: &'static str, label: &'static str, on: bool) -> Field {
    Field {
        key,
        label,
        input: Input::Flag,
        initial: if on { "true" } else { "false" },
        live: None,
    }
}

const fn choice(key: &'static str, label: &'static str, choices: &'static [Choice]) -> Field {
    Field {
        key,
        label,
        input: Input::Choice(choices),
        initial: choices[0].value,
        live: None,
    }
}

const fn option(value: &'static str, label: &'static str) -> Choice {
    Choice { value, label }
}

const MONSTER: Field = text("monster", "Monster", "Frogzard, or * for any");
const ITEM: Field = text("item", "Item", "Name or item ID");
const ITEMS: Field = text("items", "Items", "Tainted Gem, 18927");
const QUANTITY: Field = whole("quantity", "Quantity", (1, MAX_QUANTITY), "1", "");
const QUEST: Field = whole("quest", "Quest ID", (1, MAX_ID), "", "");
const MAP: Field = text("map", "Map", "battleon").live(Live::Map);
const CELL: Field = text("cell", "Cell", "Enter").live(Live::Cell);
const PAD: Field = text("pad", "Pad", "Spawn").live(Live::Pad);
const PLAYER: Field = text("player", "Player", "Username");
const SKILL: Field = choice(
    "skill",
    "Skill",
    &[
        option("1", "1"),
        option("2", "2"),
        option("3", "3"),
        option("4", "4"),
        option("5", "Consumable"),
        option("0", "Auto attack"),
    ],
);
const BOUND: Field = choice(
    "is",
    "Is",
    &[option("atMost", "At most"), option("atLeast", "At least")],
);
const PERCENT: Field = whole("percent", "Percent", (0, 100), "50", "");
const STATE: Field = choice(
    "on",
    "Set to",
    &[option("true", "On"), option("false", "Off")],
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Kill,
    KillFor,
    Hunt,
    Attack,
    UseSkill,
    Rest,
    ExitCombat,
    JoinMap,
    JumpToCell,
    WalkTo,
    GoToPlayer,
    SetSpawn,
    MapItem,
    Equip,
    Unequip,
    UseItem,
    EquipOutfit,
    PickUp,
    RejectDrop,
    Deposit,
    Withdraw,
    SwapBank,
    Buy,
    Sell,
    AcceptQuest,
    CompleteQuest,
    AutoDrops,
    AutoQuests,
    AutoBoosts,
    GameOption,
    Delay,
    LeaveLoop,
    Stop,
    Log,
    Beep,
    Packet,
    DropRule,
    Note,
}

impl Spec for Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Kill => "Kill",
            Kind::KillFor => "Kill for item",
            Kind::Hunt => "Go to monster",
            Kind::Attack => "Attack",
            Kind::UseSkill => "Use skill",
            Kind::Rest => "Rest",
            Kind::ExitCombat => "Exit combat",
            Kind::JoinMap => "Join map",
            Kind::JumpToCell => "Jump to cell",
            Kind::WalkTo => "Walk to",
            Kind::GoToPlayer => "Go to player",
            Kind::SetSpawn => "Set spawn point",
            Kind::MapItem => "Get map item",
            Kind::Equip => "Equip item",
            Kind::Unequip => "Unequip item",
            Kind::UseItem => "Use item",
            Kind::EquipOutfit => "Equip outfit",
            Kind::PickUp => "Pick up drop",
            Kind::RejectDrop => "Reject drop",
            Kind::Deposit => "Put in bank",
            Kind::Withdraw => "Take from bank",
            Kind::SwapBank => "Swap with bank",
            Kind::Buy => "Buy item",
            Kind::Sell => "Sell item",
            Kind::AcceptQuest => "Accept quest",
            Kind::CompleteQuest => "Turn in quest",
            Kind::AutoDrops => "Pick up drops automatically",
            Kind::AutoQuests => "Turn in quests automatically",
            Kind::AutoBoosts => "Use boosts automatically",
            Kind::GameOption => "Set game option",
            Kind::Delay => "Wait",
            Kind::LeaveLoop => "Leave loop",
            Kind::Stop => "Stop script",
            Kind::Log => "Log message",
            Kind::Beep => "Beep",
            Kind::Packet => "Send packet",
            Kind::DropRule => "Set drop rule",
            Kind::Note => "Note",
        }
    }

    fn fields(self) -> &'static [Field] {
        const RULE: Field = choice(
            "rule",
            "Rule",
            &[
                option("acceptAc", "Pick up AC drops"),
                option("acceptNonAc", "Pick up non-AC drops"),
                option("rejectOthers", "Reject other drops"),
            ],
        );
        const WHERE: Field = choice(
            "where",
            "Look in",
            &[option("map", "Whole map"), option("cell", "This cell")],
        );
        const TURN_INS: Field = choice(
            "turnIns",
            "Turn in",
            &[option("once", "Once"), option("max", "As many as possible")],
        );
        const OPTION: Field = choice(
            "option",
            "Option",
            &[
                option("infiniteRange", "Infinite range"),
                option("provokeCell", "Provoke cell"),
                option("enemyMagnet", "Enemy magnet"),
                option("skipCutscenes", "Skip cutscenes"),
                option("hidePlayers", "Hide players"),
                option("animations", "Animations"),
                option("collisions", "Collisions"),
                option("antiCounter", "Anti-counter"),
                option("antiAfk", "Anti-AFK"),
                option("autoZone", "Auto zone"),
            ],
        );
        const THEN: Field = choice(
            "then",
            "Then",
            &[
                option("nothing", "Stay logged in"),
                option("logout", "Log out"),
                option("close", "Close the tab"),
            ],
        );
        match self {
            Kind::Kill | Kind::Hunt | Kind::Attack => const { &[MONSTER] },
            Kind::KillFor => const { &[MONSTER, ITEM, QUANTITY, WHERE] },
            Kind::UseSkill => const { &[SKILL, flag("wait", "Wait for cooldown", true)] },
            Kind::Rest => const { &[flag("full", "Until full", true)] },
            Kind::ExitCombat | Kind::SetSpawn | Kind::LeaveLoop => const { &[] },
            Kind::JoinMap => const { &[MAP, CELL, PAD] },
            Kind::JumpToCell => const { &[CELL, PAD] },
            Kind::WalkTo => {
                const {
                    &[
                        whole("x", "X", (0, 2000), "", ""),
                        whole("y", "Y", (0, 2000), "", ""),
                    ]
                }
            }
            Kind::GoToPlayer => const { &[PLAYER] },
            Kind::MapItem => const { &[whole("item", "Item ID", (1, MAX_ID), "", "")] },
            Kind::Equip | Kind::Unequip | Kind::UseItem | Kind::PickUp | Kind::RejectDrop => {
                const { &[ITEM] }
            }
            Kind::EquipOutfit => const { &[text("outfit", "Outfit", "Outfit name")] },
            Kind::Deposit | Kind::Withdraw | Kind::AutoDrops => const { &[ITEMS] },
            Kind::SwapBank => {
                const {
                    &[
                        text("out", "From inventory", "Name or item ID"),
                        text("in", "From bank", "Name or item ID"),
                    ]
                }
            }
            Kind::Buy => {
                const {
                    &[
                        whole("shop", "Shop ID", (1, MAX_ID), "", ""),
                        ITEM,
                        QUANTITY,
                    ]
                }
            }
            Kind::Sell => {
                const {
                    &[
                        ITEM,
                        whole("quantity", "Quantity", (1, MAX_QUANTITY), "", "All"),
                    ]
                }
            }
            Kind::AcceptQuest => const { &[QUEST] },
            Kind::CompleteQuest => {
                const {
                    &[
                        QUEST,
                        whole("reward", "Reward item ID", (1, MAX_ID), "", "None"),
                        TURN_INS,
                    ]
                }
            }
            Kind::AutoQuests => const { &[text("quests", "Quests", "2857, 6552:45230")] },
            Kind::AutoBoosts => const { &[text("items", "Boosts", "Gold Boost! (60 min)")] },
            Kind::GameOption => const { &[OPTION, STATE] },
            Kind::Delay => const { &[whole("ms", "Milliseconds", (0, 86_400_000), "1000", "")] },
            Kind::Stop => const { &[THEN] },
            Kind::Log => const { &[text("message", "Message", "Text for the script log")] },
            Kind::Beep => const { &[whole("times", "Times", (1, 10), "1", "")] },
            Kind::Packet => const { &[text("packet", "Packet", "%xt%zm%cmd%1%…%")] },
            Kind::DropRule => const { &[RULE, STATE] },
            Kind::Note => const { &[text("text", "Text", "A heading or a reminder")] },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CheckKind {
    HasItem,
    HasTempItem,
    BankHas,
    OwnsItem,
    DropWaiting,
    Equipped,
    QuestInProgress,
    QuestCanComplete,
    QuestCompleted,
    InMap,
    InCell,
    Hp,
    Mp,
    Gold,
    Level,
    MonsterAlive,
    PlayerHere,
    HasAura,
    HasTarget,
    Alive,
    InCombat,
    Member,
    BagSpace,
    SkillReady,
    FactionRank,
}

impl CheckKind {
    pub(crate) const ALL: [CheckKind; 25] = [
        CheckKind::HasItem,
        CheckKind::HasTempItem,
        CheckKind::BankHas,
        CheckKind::OwnsItem,
        CheckKind::DropWaiting,
        CheckKind::Equipped,
        CheckKind::BagSpace,
        CheckKind::QuestInProgress,
        CheckKind::QuestCanComplete,
        CheckKind::QuestCompleted,
        CheckKind::InMap,
        CheckKind::InCell,
        CheckKind::MonsterAlive,
        CheckKind::PlayerHere,
        CheckKind::Hp,
        CheckKind::Mp,
        CheckKind::HasAura,
        CheckKind::HasTarget,
        CheckKind::SkillReady,
        CheckKind::Alive,
        CheckKind::InCombat,
        CheckKind::Gold,
        CheckKind::Level,
        CheckKind::FactionRank,
        CheckKind::Member,
    ];
}

impl Spec for CheckKind {
    fn label(self) -> &'static str {
        match self {
            CheckKind::HasItem => "Inventory has item",
            CheckKind::HasTempItem => "Temporary inventory has item",
            CheckKind::BankHas => "Bank has item",
            CheckKind::OwnsItem => "Item is owned anywhere",
            CheckKind::DropWaiting => "Drop is waiting",
            CheckKind::Equipped => "Item is equipped",
            CheckKind::QuestInProgress => "Quest is in progress",
            CheckKind::QuestCanComplete => "Quest can be turned in",
            CheckKind::QuestCompleted => "Quest was completed",
            CheckKind::InMap => "In map",
            CheckKind::InCell => "In cell",
            CheckKind::Hp => "HP",
            CheckKind::Mp => "MP",
            CheckKind::Gold => "Gold is at least",
            CheckKind::Level => "Level is at least",
            CheckKind::MonsterAlive => "Monster is alive",
            CheckKind::PlayerHere => "Player is in the room",
            CheckKind::HasAura => "Aura is active",
            CheckKind::HasTarget => "Has a target",
            CheckKind::Alive => "Is alive",
            CheckKind::InCombat => "Is in combat",
            CheckKind::Member => "Is a member",
            CheckKind::BagSpace => "Free bag slots are at least",
            CheckKind::SkillReady => "Skill is ready",
            CheckKind::FactionRank => "Faction rank is at least",
        }
    }

    fn fields(self) -> &'static [Field] {
        match self {
            CheckKind::HasItem
            | CheckKind::HasTempItem
            | CheckKind::BankHas
            | CheckKind::OwnsItem => const { &[ITEM, QUANTITY] },
            CheckKind::DropWaiting | CheckKind::Equipped => const { &[ITEM] },
            CheckKind::QuestInProgress
            | CheckKind::QuestCanComplete
            | CheckKind::QuestCompleted => const { &[QUEST] },
            CheckKind::InMap => const { &[MAP] },
            CheckKind::InCell => const { &[CELL] },
            CheckKind::Hp | CheckKind::Mp => const { &[BOUND, PERCENT] },
            CheckKind::Gold => const { &[whole("amount", "Gold", (0, 999_999_999), "", "")] },
            CheckKind::Level => const { &[whole("level", "Level", (1, 100), "", "")] },
            CheckKind::MonsterAlive => const { &[MONSTER] },
            CheckKind::PlayerHere => const { &[PLAYER] },
            CheckKind::HasAura => const { &[text("aura", "Aura", "Aura name")] },
            CheckKind::HasTarget | CheckKind::Alive | CheckKind::InCombat | CheckKind::Member => {
                const { &[] }
            }
            CheckKind::BagSpace => const { &[whole("slots", "Slots", (1, 999), "1", "")] },
            CheckKind::SkillReady => const { &[SKILL] },
            CheckKind::FactionRank => {
                const {
                    &[
                        text("faction", "Faction", "Good"),
                        whole("rank", "Rank", (1, 10), "10", ""),
                    ]
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Argument {
    pub(crate) label: Option<&'static str>,
    pub(crate) value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) command: String,
    pub(crate) arguments: Vec<Argument>,
}

impl Call {
    pub(crate) fn bare(command: &str) -> Self {
        Self {
            command: command.to_owned(),
            arguments: Vec::new(),
        }
    }

    pub(crate) fn text(&self) -> String {
        if self.arguments.is_empty() {
            return self.command.clone();
        }
        let arguments: Vec<String> = self
            .arguments
            .iter()
            .map(|argument| match argument.label {
                Some(label) => format!("{label} {}", argument.value),
                None => argument.value.clone(),
            })
            .collect();
        format!("{} ({})", self.command, arguments.join(", "))
    }
}

impl<K: Spec> Filled<K> {
    fn arguments(&self) -> impl Iterator<Item = Argument> + '_ {
        self.values().filter_map(|(field, value)| {
            let value = value.trim();
            match field.input {
                Input::Text { .. } | Input::Whole { .. } => (!value.is_empty()).then(|| Argument {
                    label: Some(field.label),
                    value: value.to_owned(),
                }),
                Input::Choice(_) => Some(Argument {
                    label: Some(field.label),
                    value: field.choice_label(value).to_owned(),
                }),
                Input::Flag => (value == "true").then(|| Argument {
                    label: None,
                    value: field.label.to_owned(),
                }),
            }
        })
    }
}

impl Check {
    fn call(&self, command: &str) -> Call {
        let condition = Argument {
            label: None,
            value: self.test.kind().label().to_owned(),
        };
        Call {
            command: if self.negated {
                format!("{command} not")
            } else {
                command.to_owned()
            },
            arguments: std::iter::once(condition)
                .chain(self.test.arguments())
                .collect(),
        }
    }
}

impl Step {
    pub(crate) fn call(&self) -> Call {
        let title = self.title();
        let plain = |arguments| Call {
            command: title.to_owned(),
            arguments,
        };
        match &self.node {
            Node::Do(action) => plain(action.arguments().collect()),
            Node::If { when, .. } | Node::While { when, .. } => when.call(title),
            Node::Wait { until, timeout } => {
                let mut call = until.call(title);
                let timeout = timeout.trim();
                if !timeout.is_empty() {
                    call.arguments.push(Argument {
                        label: Some("Give up after"),
                        value: format!("{timeout} s"),
                    });
                }
                call
            }
            Node::Repeat { times, .. } => {
                let times = times.trim();
                plain(
                    (!times.is_empty())
                        .then(|| Argument {
                            label: Some("Times"),
                            value: times.to_owned(),
                        })
                        .into_iter()
                        .collect(),
                )
            }
            Node::Forever { .. } => plain(Vec::new()),
        }
    }

    pub(crate) fn title(&self) -> &'static str {
        match &self.node {
            Node::Do(action) => action.kind().label(),
            Node::If { .. } => Template::If.label(),
            Node::While { .. } => Template::While.label(),
            Node::Repeat { .. } => Template::Repeat.label(),
            Node::Forever { .. } => Template::Forever.label(),
            Node::Wait { .. } => Template::Wait.label(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) shows: Template,
    pub(crate) adds: &'static [Template],
}

const fn section(adds: &'static [Template]) -> Section {
    Section {
        shows: adds[0],
        adds,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    Combat,
    Map,
    Item,
    Quest,
    Logic,
    Misc,
}

impl Group {
    pub(crate) const ALL: [Group; 6] = [
        Group::Combat,
        Group::Map,
        Group::Item,
        Group::Quest,
        Group::Logic,
        Group::Misc,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Group::Combat => "Combat",
            Group::Map => "Map",
            Group::Item => "Item",
            Group::Quest => "Quest",
            Group::Logic => "Logic",
            Group::Misc => "Misc",
        }
    }

    pub(crate) fn sections(self) -> &'static [Section] {
        use Template::Do;
        match self {
            Group::Combat => {
                const {
                    &[
                        section(&[Do(Kind::Kill), Do(Kind::Attack), Do(Kind::Hunt)]),
                        section(&[Do(Kind::KillFor)]),
                        section(&[Do(Kind::UseSkill)]),
                        section(&[Do(Kind::Rest), Do(Kind::ExitCombat)]),
                    ]
                }
            }
            Group::Map => {
                const {
                    &[
                        section(&[Do(Kind::JoinMap), Do(Kind::JumpToCell), Do(Kind::SetSpawn)]),
                        section(&[Do(Kind::WalkTo)]),
                        section(&[Do(Kind::GoToPlayer)]),
                        section(&[Do(Kind::MapItem)]),
                    ]
                }
            }
            Group::Item => {
                const {
                    &[
                        section(&[
                            Do(Kind::Equip),
                            Do(Kind::Unequip),
                            Do(Kind::UseItem),
                            Do(Kind::PickUp),
                            Do(Kind::RejectDrop),
                        ]),
                        section(&[Do(Kind::EquipOutfit)]),
                        section(&[Do(Kind::Deposit), Do(Kind::Withdraw)]),
                        section(&[Do(Kind::SwapBank)]),
                        section(&[Do(Kind::Buy)]),
                        section(&[Do(Kind::Sell)]),
                        section(&[Do(Kind::AutoDrops)]),
                        section(&[Do(Kind::DropRule)]),
                        section(&[Do(Kind::AutoBoosts)]),
                    ]
                }
            }
            Group::Quest => {
                const {
                    &[
                        Section {
                            shows: Do(Kind::CompleteQuest),
                            adds: &[Do(Kind::AcceptQuest), Do(Kind::CompleteQuest)],
                        },
                        section(&[Do(Kind::AutoQuests)]),
                    ]
                }
            }
            Group::Logic => {
                const {
                    &[
                        section(&[Template::If, Template::While]),
                        section(&[Template::Wait]),
                        section(&[Template::Repeat]),
                        section(&[Template::Forever, Do(Kind::LeaveLoop)]),
                        section(&[Do(Kind::Delay)]),
                        section(&[Do(Kind::Stop)]),
                    ]
                }
            }
            Group::Misc => {
                const {
                    &[
                        section(&[Do(Kind::Log)]),
                        section(&[Do(Kind::Packet)]),
                        section(&[Do(Kind::Note)]),
                        section(&[Do(Kind::Beep)]),
                        section(&[Do(Kind::GameOption)]),
                    ]
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Template {
    Do(Kind),
    If,
    While,
    Repeat,
    Forever,
    Wait,
}

impl Template {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Template::Do(kind) => kind.label(),
            Template::If => "If",
            Template::While => "Repeat while",
            Template::Repeat => "Repeat",
            Template::Forever => "Repeat forever",
            Template::Wait => "Wait until",
        }
    }

    pub(crate) fn build(self) -> Step {
        Step::new(match self {
            Template::Do(kind) => Node::Do(Action::new(kind)),
            Template::If => Node::If {
                when: Check::new(CheckKind::HasItem),
                then: Vec::new(),
                otherwise: None,
            },
            Template::While => Node::While {
                when: Check::new(CheckKind::HasItem),
                body: Vec::new(),
            },
            Template::Repeat => Node::Repeat {
                times: "10".into(),
                body: Vec::new(),
            },
            Template::Forever => Node::Forever { body: Vec::new() },
            Template::Wait => Node::Wait {
                until: Check::new(CheckKind::HasItem),
                timeout: String::new(),
            },
        })
    }

    pub(crate) fn fill(self, from: &Step) -> Step {
        let mut step = self.build();
        match (&mut step.node, &from.node) {
            (Node::Do(action), Node::Do(given)) => *action = given.recast(action.kind()),
            (Node::Repeat { times, .. }, Node::Repeat { times: given, .. }) => {
                times.clone_from(given);
            }
            (
                Node::Wait { until, timeout },
                Node::Wait {
                    until: when,
                    timeout: given,
                },
            ) => {
                until.clone_from(when);
                timeout.clone_from(given);
            }
            (node, given) => {
                if let (Some(check), Some(given)) = (node.check_mut(), given.check()) {
                    check.clone_from(given);
                }
            }
        }
        step
    }
}
