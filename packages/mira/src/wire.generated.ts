import type { Equals } from "effect/Types";
import type * as Sdk from "./mira.ts";
import type { Amount, Bound, Json } from "./mira.ts";

type MonsterQuery = string | { monMapId: number };
type Target = {
  target: MonsterQuery;
  players: ReadonlyArray<number>;
  on: { type: "focus" } | { type: "message"; includes: string };
  skips: boolean;
};
type Answered = { lease: number; cast: boolean };
type RenderingMode = "full" | "interface-only" | "minimal";
type Rooms = { kind: "public" } | { kind: "private"; room?: number | null | undefined };
type WatchdogAction = "restart" | "relogin";
type RulePatch = {
  action?: WatchdogAction | null | undefined;
  minutes?: number | null | undefined;
};
type Registered = { questId: number; rewardItemId?: number | null | undefined };
type ItemQuery = string | { itemId: number };
type FactionQuery = string | { factionId: number };
type Boost = "gold" | "xp" | "rep" | "classPoints";
type Skill = 0 | 1 | 2 | 3 | 4 | 5;
type OnCooldown = "skip" | "wait";
type Trigger = { includes: string; skill: Skill };
type Who = "me" | "anyAlly";
type Holder = "me" | "target";
type Measure = "stacks" | "value";
type Condition =
  | ({ type: "hp"; of: Who } & Bound<Amount>)
  | ({ type: "mp" } & Bound<Amount>)
  | ({ type: "aura"; on: Holder; name: string; measure?: Measure | undefined } & Bound<number>);
type PriorityStep = {
  skill: Skill;
  when?: ReadonlyArray<Condition> | undefined;
  pauseAfter?: number | undefined;
};
type Step = {
  skill: Skill;
  when?: ReadonlyArray<Condition> | undefined;
  pauseAfter?: number | undefined;
  onCooldown?: OnCooldown | null | undefined;
};
type Profile = {
  onCooldown: OnCooldown;
  triggers?: ReadonlyArray<Trigger> | undefined;
  priority?: ReadonlyArray<PriorityStep> | undefined;
  steps: ReadonlyArray<Step>;
};
type Pool = "bag" | "misc";
type Slot = "weapon" | "class" | "helm" | "cape";
type ShopItemQuery = { shopItemId: number } | ItemQuery;
type Sender = "client" | "server";
type GameEventKind =
  | "monsterDeath"
  | "itemDrop"
  | "afk"
  | "zone"
  | "mapJoined"
  | "cellChanged"
  | "playerJoined"
  | "playerLeft"
  | "logout"
  | "playerState"
  | "monsterRespawn"
  | "counterAttackStart"
  | "counterAttackStop"
  | "auraAdded"
  | "auraRemoved"
  | "message"
  | "itemAdded"
  | "questCompleted";
type Field = string | boolean | { number: string } | null;
type WireFilter = { type: GameEventKind; fields: ReadonlyArray<readonly [string, Field]> };
type Method = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS";

export const eventFields = {
  monsterDeath: { monMapId: "integer" },
  itemDrop: { itemId: "integer", name: "string", quantity: "integer" },
  afk: { username: "string", self: "boolean", afk: "boolean" },
  zone: { zone: "string" },
  mapJoined: { map: "string" },
  cellChanged: { username: "string", self: "boolean", cell: "string", pad: "string" },
  playerJoined: { username: "string", self: "boolean" },
  playerLeft: { username: "string", self: "boolean" },
  logout: {},
  playerState: { username: "string", self: "boolean", state: ["dead", "idle", "combat"] },
  monsterRespawn: { monMapId: "integer" },
  counterAttackStart: { monMapId: "integer" },
  counterAttackStop: { monMapId: "integer" },
  auraAdded: {
    name: "string",
    targetType: ["monster", "player"],
    targetId: "integer",
    self: "boolean",
    duration: "number?",
    icon: "string?",
  },
  auraRemoved: {
    name: "string",
    targetType: ["monster", "player"],
    targetId: "integer",
    self: "boolean",
  },
  message: { text: "string", monMapId: "integer?" },
  itemAdded: { itemId: "integer", name: "string", quantity: "integer", temp: "boolean" },
  questCompleted: { questId: "integer", name: "string" },
} as const;

export type WireFields = { readonly [key: string]: WireShape };
export type WireShape =
  | "scalar"
  | "json"
  | readonly [WireShape]
  | readonly [tag: string, variants: { readonly [value: string]: WireFields }]
  | WireFields;

const monsterQuery = { monMapId: "scalar" } as const;
const target = {
  target: monsterQuery,
  players: ["scalar"],
  on: ["type", { focus: { type: "scalar" }, message: { type: "scalar", includes: "scalar" } }],
  skips: "scalar",
} as const;
const answered = { lease: "scalar", cast: "scalar" } as const;
const rooms = [
  "kind",
  { public: { kind: "scalar" }, private: { kind: "scalar", room: "scalar" } },
] as const;
const rulePatch = { action: "scalar", minutes: "scalar" } as const;
const registered = { questId: "scalar", rewardItemId: "scalar" } as const;
const itemQuery = { itemId: "scalar" } as const;
const factionQuery = { factionId: "scalar" } as const;
const trigger = { includes: "scalar", skill: "scalar" } as const;
const condition = [
  "type",
  {
    hp: { type: "scalar", of: "scalar", atMost: "scalar", atLeast: "scalar" },
    mp: { type: "scalar", atMost: "scalar", atLeast: "scalar" },
    aura: {
      type: "scalar",
      on: "scalar",
      name: "scalar",
      measure: "scalar",
      atMost: "scalar",
      atLeast: "scalar",
    },
  },
] as const;
const priorityStep = { skill: "scalar", when: [condition], pauseAfter: "scalar" } as const;
const step = {
  skill: "scalar",
  when: [condition],
  pauseAfter: "scalar",
  onCooldown: "scalar",
} as const;
const profile = {
  onCooldown: "scalar",
  triggers: [trigger],
  priority: [priorityStep],
  steps: [step],
} as const;
const shopItemQuery = { shopItemId: "scalar", itemId: "scalar" } as const;
const field = { number: "scalar" } as const;
const wireFilter = { type: "scalar", fields: [[field]] } as const;

export const wireFields: {
  readonly [D in Exclude<keyof WireArgs, "http">]: { readonly [op: string]: WireFields };
} = {
  army: {
    start: { name: "scalar", timeoutMs: "scalar" },
    sync: { label: "scalar", timeoutMs: "scalar" },
    gather: { label: "scalar", value: "json", timeoutMs: "scalar" },
    until: { label: "scalar", done: "scalar" },
    report: { done: "scalar" },
    settle: { timeoutMs: "scalar" },
    gear: { name: "scalar" },
    rotate: { label: "scalar", players: ["scalar"] },
    turn: { label: "scalar", acted: "scalar" },
    leave: { label: "scalar" },
    loopTaunt: { plan: [[target]], timeoutMs: "scalar" },
    tauntTurn: { answered: answered },
  },
  auth: { connect: { server: "scalar" } },
  autoRelogin: {
    update: {
      enabled: "scalar",
      server: "scalar",
      delaySeconds: "scalar",
      retries: "scalar",
      backoffSeconds: "scalar",
      backoffCapSeconds: "scalar",
    },
  },
  settings: {
    update: {
      temporary: "scalar",
      infiniteRange: "scalar",
      provokeCell: "scalar",
      enemyMagnet: "scalar",
      skipCutscenes: "scalar",
      hidePlayers: "scalar",
      rendering: "scalar",
      animations: "scalar",
      collisions: "scalar",
      ads: "scalar",
      walkSpeed: "scalar",
      frameRate: "scalar",
      customName: "scalar",
      customGuild: "scalar",
      antiCounter: "scalar",
      antiAfk: "scalar",
      autoZone: "scalar",
    },
  },
  scriptOptions: {
    update: {
      safeStartStop: "scalar",
      restartAfterReconnect: "scalar",
      rooms: rooms,
      stalled: rulePatch,
      every: rulePatch,
    },
  },
  questRegistry: {
    register: { quests: [registered], temporary: "scalar" },
    unregister: { questIds: ["scalar"] },
    configure: {
      temporary: "scalar",
      enabled: "scalar",
      acceptRewards: "scalar",
      acceptRequirements: "scalar",
    },
  },
  dropRegistry: {
    register: { items: [itemQuery], temporary: "scalar" },
    unregister: { items: [itemQuery] },
    configure: {
      temporary: "scalar",
      enabled: "scalar",
      acceptAc: "scalar",
      acceptAcMemberOnly: "scalar",
      acceptNonAc: "scalar",
      acceptNonAcMemberOnly: "scalar",
      rejectOthers: "scalar",
    },
  },
  boostRegistry: {
    register: { items: [itemQuery], temporary: "scalar" },
    unregister: { items: [itemQuery] },
    configure: { temporary: "scalar", enabled: "scalar" },
  },
  player: {
    waitForCombatExit: { timeoutMs: "scalar" },
    faction: { query: factionQuery },
    factionRank: { query: factionQuery },
    factionRep: { query: factionQuery },
    hasBoost: { kind: "scalar" },
    joinMap: { map: "scalar", cell: "scalar", pad: "scalar", rooms: rooms },
    jumpToCell: { cell: "scalar", pad: "scalar" },
    goToPlayer: { username: "scalar" },
    walkTo: { x: "scalar", y: "scalar", speed: "scalar" },
    rest: { untilFull: "scalar" },
    aura: { name: "scalar" },
    hasAura: { name: "scalar" },
    equipOutfit: { name: "scalar", keepColors: "scalar" },
    wearOutfit: { name: "scalar", keepColors: "scalar" },
  },
  follow: { start: { username: "scalar" } },
  players: { get: { username: "scalar" } },
  world: {
    monsters: { cell: "scalar" },
    monster: { query: monsterQuery },
    monsterAvailable: { query: monsterQuery },
    monsterDrops: { query: monsterQuery },
    setSpawnPoint: { cell: "scalar", pad: "scalar" },
    mapItem: { itemId: "scalar" },
    loadSwf: { swf: "scalar" },
  },
  combat: {
    attack: { query: monsterQuery },
    useSkill: { skill: "scalar", target: monsterQuery, force: "scalar", waitUntilReady: "scalar" },
    canUseSkill: { skill: "scalar" },
    skillCooldown: { skill: "scalar" },
    kill: {
      query: monsterQuery,
      skills: ["scalar"],
      skillIntervalMs: "scalar",
      targetPriority: [monsterQuery],
      profile: profile,
    },
    hunt: { query: monsterQuery, preferMostMatches: "scalar" },
    farm: {
      monster: monsterQuery,
      item: itemQuery,
      quantity: "scalar",
      stayInCell: "scalar",
      preferMostMatches: "scalar",
      skills: ["scalar"],
      skillIntervalMs: "scalar",
      targetPriority: [monsterQuery],
      profile: profile,
    },
  },
  inventory: {
    item: { query: itemQuery },
    quantity: { query: itemQuery },
    contains: { query: itemQuery, quantity: "scalar" },
    equipped: { query: itemQuery },
    usedSlots: { pool: "scalar" },
    availableSlots: { pool: "scalar" },
    equip: { query: itemQuery, wear: "scalar" },
    equipByEnhancement: {
      enhancement: "scalar",
      special: "scalar",
      slot: "scalar",
      wear: "scalar",
    },
    unequip: { query: itemQuery },
    wear: { query: itemQuery },
    use: { query: itemQuery },
  },
  tempInventory: {
    item: { query: itemQuery },
    quantity: { query: itemQuery },
    contains: { query: itemQuery, quantity: "scalar" },
  },
  bank: {
    item: { query: itemQuery },
    quantity: { query: itemQuery },
    contains: { query: itemQuery, quantity: "scalar" },
    deposit: { query: itemQuery },
    withdraw: { query: itemQuery },
    swap: { inventoryQuery: itemQuery, bankQuery: itemQuery },
  },
  house: {
    item: { query: itemQuery },
    quantity: { query: itemQuery },
    contains: { query: itemQuery, quantity: "scalar" },
  },
  items: {
    contains: { query: itemQuery, quantity: "scalar" },
    ensure: { query: itemQuery, quantity: "scalar" },
  },
  quests: {
    get: { questId: "scalar", silent: "scalar" },
    loadBatch: { questIds: ["scalar"], silent: "scalar" },
    inProgress: { questId: "scalar" },
    available: { questId: "scalar" },
    canComplete: { questId: "scalar" },
    maxTurnIns: { questId: "scalar" },
    accept: { questId: "scalar", silent: "scalar" },
    acceptBatch: { questIds: ["scalar"], silent: "scalar" },
    complete: { questId: "scalar", turnIns: "scalar", rewardItemId: "scalar" },
    abandon: { questId: "scalar" },
    history: { questId: "scalar", silent: "scalar" },
    fakeComplete: { questId: "scalar", silent: "scalar" },
  },
  drops: {
    item: { query: itemQuery },
    contains: { query: itemQuery, quantity: "scalar" },
    accept: { query: itemQuery },
    reject: { query: itemQuery },
  },
  shops: {
    load: { shopId: "scalar" },
    loadHairShop: { shopId: "scalar" },
    item: { query: shopItemQuery },
    isOpen: { shopId: "scalar" },
    close: { shopId: "scalar" },
    canBuy: { query: shopItemQuery, quantity: "scalar" },
    maxBuyQuantity: { query: shopItemQuery },
    buy: { query: shopItemQuery, quantity: "scalar" },
    sell: { query: itemQuery, quantity: "scalar" },
    enhanceItem: { query: itemQuery, enhancement: "scalar", special: "scalar" },
  },
  packets: {
    subscribe: { id: "scalar", from: "scalar", cmds: ["scalar"] },
    sendToServer: { packet: "scalar" },
    sendToClient: { data: "json" },
  },
  events: { subscribe: { id: "scalar", filter: wireFilter } },
  feeds: { next: { id: "scalar" }, close: { id: "scalar" } },
  flash: {
    get: { path: "scalar" },
    getStatic: { path: "scalar" },
    isNull: { path: "scalar" },
    set: { path: "scalar", value: "json" },
    call: { path: "scalar", args: ["json"] },
  },
  fs: {
    read: { path: "scalar" },
    readChunk: { path: "scalar", offset: "scalar", maxBytes: "scalar" },
    snapshot: { path: "scalar" },
    create: { path: "scalar", text: "scalar" },
    commit: { path: "scalar", text: "scalar", version: "scalar" },
    write: { path: "scalar", text: "scalar" },
    append: { path: "scalar", text: "scalar" },
    list: { path: "scalar" },
    stat: { path: "scalar" },
    remove: { path: "scalar" },
  },
  fileWatch: {
    open: { id: "scalar", path: "scalar" },
    next: { id: "scalar" },
    close: { id: "scalar" },
  },
  script: { beep: { times: "scalar" } },
  session: { get: { username: "scalar" }, watch: { username: "scalar", after: "scalar" } },
};

export type Settled<A> = { readonly ok: A } | { readonly error: string };

type Flat<T> = T extends object ? { [K in keyof T]: T[K] } : T;
type Matches<SdkType, RustType> = Equals<Flat<SdkType>, Flat<RustType>>;
type Check<T extends true> = T;
export type ReplyContracts = [
  Check<
    Matches<
      Sdk.ArmyInfo,
      {
        readonly name: string;
        readonly number: number;
        readonly size: number;
        readonly room: number;
        readonly players: ReadonlyArray<string>;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Server,
      {
        readonly name: string;
        readonly players: number;
        readonly maxPlayers: number;
        readonly online: boolean;
        readonly membersOnly: boolean;
      }
    >
  >,
  Check<
    Matches<
      Sdk.ConnectResult,
      | { readonly ok: true }
      | {
          readonly ok: false;
          readonly reason:
            | "full"
            | "offline"
            | "notFound"
            | "membersOnly"
            | "chatRestricted"
            | "emailUnconfirmed"
            | "testClientOnly"
            | "other"
            | "notReady"
            | "timedOut";
          readonly message: string;
        }
    >
  >,
  Check<
    Matches<
      Sdk.AutoReloginSettings,
      { readonly enabled: boolean; readonly server: string | null } & {
        readonly delaySeconds: number;
        readonly retries: number;
        readonly backoffSeconds: number;
        readonly backoffCapSeconds: number;
      }
    >
  >,
  Check<Matches<Sdk.RenderingMode, "full" | "interface-only" | "minimal">>,
  Check<
    Matches<
      Sdk.GameSettings,
      { readonly frameRate: number | null } & {
        readonly infiniteRange: boolean;
        readonly provokeCell: boolean;
        readonly enemyMagnet: boolean;
        readonly skipCutscenes: boolean;
        readonly hidePlayers: boolean;
        readonly rendering: Sdk.RenderingMode;
        readonly animations: boolean;
        readonly collisions: boolean;
        readonly ads: boolean;
        readonly walkSpeed: number;
        readonly customName: string | null;
        readonly customGuild: string | null;
        readonly antiCounter: boolean;
        readonly antiAfk: boolean;
        readonly autoZone: boolean;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Rooms,
      | ({ readonly kind: "private" } & { readonly room: number | null })
      | { readonly kind: "public" }
    >
  >,
  Check<Matches<Sdk.WatchdogAction, "restart" | "relogin">>,
  Check<
    Matches<
      Sdk.WatchdogRule,
      { readonly action: Sdk.WatchdogAction | null; readonly minutes: number }
    >
  >,
  Check<
    Matches<
      Sdk.ScriptOptions,
      {
        readonly safeStartStop: boolean;
        readonly restartAfterReconnect: boolean;
        readonly rooms: Sdk.Rooms;
        readonly stalled: Sdk.WatchdogRule;
        readonly every: Sdk.WatchdogRule;
      }
    >
  >,
  Check<
    Matches<Sdk.RegisteredQuest, { readonly questId: number; readonly rewardItemId: number | null }>
  >,
  Check<
    Matches<
      Sdk.QuestConfig,
      {
        readonly enabled: boolean;
        readonly acceptRewards: boolean;
        readonly acceptRequirements: boolean;
      }
    >
  >,
  Check<Matches<Sdk.ItemQuery, string | { readonly itemId: number }>>,
  Check<
    Matches<
      Sdk.DropConfig,
      {
        readonly enabled: boolean;
        readonly acceptAc: boolean;
        readonly acceptAcMemberOnly: boolean;
        readonly acceptNonAc: boolean;
        readonly acceptNonAcMemberOnly: boolean;
        readonly rejectOthers: boolean;
      }
    >
  >,
  Check<Matches<Sdk.BoostConfig, { readonly enabled: boolean }>>,
  Check<Matches<Sdk.State, "dead" | "idle" | "combat">>,
  Check<Matches<Sdk.Position, { readonly x: number; readonly y: number }>>,
  Check<
    Matches<
      Sdk.Faction,
      {
        readonly factionId: number;
        readonly name: string;
        readonly rank: number;
        readonly rep: number;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Aura,
      {
        readonly name: string;
        readonly value: number | string | null;
        readonly stack: number;
        readonly category: string | null;
        readonly icon: string | null;
        readonly persistent: boolean;
        readonly duration: number;
        readonly expiresAt: number | null;
      }
    >
  >,
  Check<
    Matches<
      Sdk.RoomPlayer,
      {
        readonly name: string;
        readonly username: string;
        readonly userId: number;
        readonly position: Sdk.Position | null;
        readonly cell: string;
        readonly pad: string;
        readonly hp: number;
        readonly maxHp: number;
        readonly mp: number;
        readonly maxMp: number;
        readonly level: number;
        readonly state: Sdk.State | null;
        readonly afk: boolean;
        readonly auras: ReadonlyArray<Sdk.Aura>;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Monster,
      {
        readonly monMapId: number;
        readonly monsterId: number;
        readonly name: string;
        readonly race: string;
        readonly cell: string;
        readonly hp: number;
        readonly maxHp: number;
        readonly level: number;
        readonly state: Sdk.State | null;
        readonly auras: ReadonlyArray<Sdk.Aura>;
        readonly aggressive: boolean;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Drop,
      {
        readonly itemId: number;
        readonly name: string;
        readonly quantity: number;
        readonly rate: number | null;
        readonly boostedRate: number | null;
        readonly eventDrop: boolean;
        readonly questGated: boolean;
        readonly requiredQuestIds: ReadonlyArray<number>;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Target,
      ({ readonly type: "monster" } & Sdk.Monster) | ({ readonly type: "player" } & Sdk.RoomPlayer)
    >
  >,
  Check<
    Matches<
      Sdk.DamageTarget,
      "all" | "undead" | "human" | "chaos" | "dragonkin" | "orc" | "drakath" | "elemental"
    >
  >,
  Check<
    Matches<
      Sdk.GearBoost,
      { readonly percent: number } & (
        | ({ readonly kind: "damage" } & { readonly against: Sdk.DamageTarget })
        | { readonly kind: "gold" | "xp" | "rep" | "classPoints" }
      )
    >
  >,
  Check<Matches<Sdk.ItemPool, "bag" | "misc" | "class" | "house">>,
  Check<
    Matches<
      Sdk.Enhancement,
      {
        readonly id: number;
        readonly level: number;
        readonly patternId: number | null;
        readonly procId: number | null;
        readonly dps: number | null;
        readonly range: number | null;
        readonly rarity: number | null;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Item,
      {
        readonly itemId: number;
        readonly charItemId: number | null;
        readonly name: string;
        readonly description: string;
        readonly quantity: number;
        readonly maxStack: number;
        readonly category: string;
        readonly slot: string;
        readonly link: string;
        readonly meta: string;
        readonly boosts: ReadonlyArray<Sdk.GearBoost>;
        readonly file: string;
        readonly equipped: boolean;
        readonly wearable: boolean;
        readonly worn: boolean;
        readonly member: boolean;
        readonly coins: boolean;
        readonly pool: Sdk.ItemPool;
        readonly classRank: number | null;
        readonly classPoints: number | null;
        readonly enhancement: Sdk.Enhancement | null;
      }
    >
  >,
  Check<
    Matches<
      Sdk.TempItem,
      {
        readonly itemId: number;
        readonly name: string;
        readonly quantity: number;
        readonly maxStack: number;
      }
    >
  >,
  Check<
    Matches<Sdk.QuestStatus, "available" | "inProgress" | "done" | "waitingForReset" | "locked">
  >,
  Check<Matches<Sdk.QuestCadence, "none" | "daily" | "weekly" | "monthly">>,
  Check<
    Matches<
      Sdk.ItemCount,
      { readonly itemId: number; readonly name: string; readonly quantity: number }
    >
  >,
  Check<Matches<Sdk.QuestRewardKind, "guaranteed" | "choice" | "roll" | "random">>,
  Check<
    Matches<
      Sdk.QuestReward,
      {
        readonly maxStack: number;
        readonly kind: Sdk.QuestRewardKind;
        readonly dropChance: number;
      } & Sdk.ItemCount
    >
  >,
  Check<
    Matches<
      Sdk.Quest,
      {
        readonly id: number;
        readonly name: string;
        readonly status: Sdk.QuestStatus;
        readonly cadence: Sdk.QuestCadence;
        readonly once: boolean;
        readonly slot: number | null;
        readonly value: number | null;
        readonly requirements: ReadonlyArray<Sdk.ItemCount>;
        readonly rewards: ReadonlyArray<Sdk.QuestReward>;
      }
    >
  >,
  Check<
    Matches<
      Sdk.ShopItem,
      {
        readonly shopItemId: number;
        readonly itemId: number;
        readonly name: string;
        readonly description: string;
        readonly category: string;
        readonly quantity: number;
        readonly maxStack: number;
        readonly cost: number;
        readonly coins: boolean;
        readonly member: boolean;
        readonly level: number;
        readonly faction: {
          readonly id: number;
          readonly name: string;
          readonly rep: number;
        } | null;
        readonly requirements: ReadonlyArray<Sdk.ItemCount>;
      }
    >
  >,
  Check<
    Matches<
      Sdk.Shop,
      {
        readonly id: number;
        readonly name: string;
        readonly merge: boolean;
        readonly limited: boolean;
        readonly house: boolean;
        readonly items: ReadonlyArray<Sdk.ShopItem>;
      }
    >
  >,
  Check<
    Matches<
      import("./fs.ts").Chunk,
      { readonly text: string; readonly nextOffset: number; readonly eof: boolean }
    >
  >,
  Check<
    Matches<
      import("./fs.ts").Entry,
      {
        readonly name: string;
        readonly kind: "file" | "folder";
        readonly size: number;
        readonly modified: number;
      }
    >
  >,
  Check<
    Matches<
      Omit<import("./http.ts").Response, "ok">,
      {
        readonly status: number;
        readonly url: string;
        readonly headers: Readonly<Record<string, string>>;
        readonly text: string;
      }
    >
  >,
  Check<
    Matches<
      Sdk.SessionPlace,
      {
        readonly server: string;
        readonly map: string;
        readonly room: number | null;
        readonly house: string | null;
        readonly cell: string;
        readonly pad: string;
      }
    >
  >,
  Check<
    Matches<
      Sdk.SessionStatus,
      { readonly self: boolean } & {
        readonly username: string;
        readonly place: Sdk.SessionPlace | null;
        readonly script: string | null;
      }
    >
  >,
];

export type DialogRequest =
  | ({ op: "alert" } & { message: string; title?: string | null | undefined })
  | ({ op: "confirm" } & {
      message: string;
      title?: string | null | undefined;
      confirm?: string | null | undefined;
      cancel?: string | null | undefined;
    })
  | ({ op: "prompt" } & {
      message: string;
      title?: string | null | undefined;
      default?: string | null | undefined;
      placeholder?: string | null | undefined;
    })
  | ({ op: "choose" } & {
      message: string;
      title?: string | null | undefined;
      choices: ReadonlyArray<string>;
    });
export type DialogReply = {
  alert: null;
  confirm: boolean;
  prompt: string | null;
  choose: number | null;
};

export type WireReply = {
  army: {
    start: Sdk.ArmyInfo | null;
    sync: null;
    gather: ReadonlyArray<Sdk.Json>;
    until: boolean;
    report: boolean;
    settle: null;
    gear: {
      readonly safeClass: string | null;
      readonly safePot: string | null;
      readonly class: string | null;
      readonly weapon: string | null;
      readonly cape: string | null;
      readonly helm: string | null;
      readonly armor: string | null;
      readonly pet: string | null;
      readonly pots: ReadonlyArray<string> | null;
      readonly scroll: string | null;
    };
    rotate: boolean;
    turn: null;
    leave: null;
    loopTaunt: null;
    tauntTurn: { readonly lease: number; readonly assignment: number } | null;
    tauntLeave: null;
  };
  auth: {
    loggedIn: boolean;
    username: string | null;
    server: string | null;
    servers: ReadonlyArray<Sdk.Server>;
    login: boolean;
    connect: Sdk.ConnectResult;
    logout: null;
  };
  autoRelogin: { get: Sdk.AutoReloginSettings; update: Sdk.AutoReloginSettings };
  settings: { get: Sdk.GameSettings; update: Sdk.GameSettings };
  scriptOptions: { get: Sdk.ScriptOptions; update: Sdk.ScriptOptions };
  questRegistry: {
    register: null;
    unregister: null;
    unregisterAll: null;
    registered: ReadonlyArray<Sdk.RegisteredQuest>;
    config: Sdk.QuestConfig;
    configure: Sdk.QuestConfig;
  };
  dropRegistry: {
    register: null;
    unregister: null;
    unregisterAll: null;
    registered: ReadonlyArray<Sdk.ItemQuery>;
    config: Sdk.DropConfig;
    configure: Sdk.DropConfig;
  };
  boostRegistry: {
    register: null;
    unregister: null;
    unregisterAll: null;
    registered: ReadonlyArray<Sdk.ItemQuery>;
    config: Sdk.BoostConfig;
    configure: Sdk.BoostConfig;
  };
  player: {
    ready: boolean;
    map: string | null;
    cell: string | null;
    pad: string | null;
    hp: number;
    maxHp: number;
    mp: number;
    maxMp: number;
    level: number;
    gold: number;
    acs: number;
    state: Sdk.State | null;
    waitForCombatExit: boolean;
    alive: boolean;
    position: Sdk.Position | null;
    className: string | null;
    userId: number;
    charId: number;
    member: boolean;
    afk: boolean;
    factions: ReadonlyArray<Sdk.Faction>;
    faction: Sdk.Faction | null;
    factionRank: number;
    factionRep: number;
    hasBoost: boolean;
    joinMap: boolean;
    jumpToCell: boolean;
    goToPlayer: boolean;
    walkTo: boolean;
    rest: boolean;
    outfits: ReadonlyArray<string>;
    auras: ReadonlyArray<Sdk.Aura>;
    aura: Sdk.Aura | null;
    hasAura: boolean;
    equipOutfit: boolean;
    wearOutfit: boolean;
  };
  follow: {
    start: null;
    next:
      | ({ readonly reason: "server" } & { readonly server: string; readonly message: string })
      | {
          readonly reason:
            | "notFound"
            | "lockedZone"
            | "roomFull"
            | "ignoringGoto"
            | "room"
            | "cell";
        }
      | null;
    stop: null;
  };
  players: { all: ReadonlyArray<Sdk.RoomPlayer>; get: Sdk.RoomPlayer | null };
  world: {
    areaId: number;
    roomNumber: number | null;
    cells: ReadonlyArray<string>;
    cellPads: ReadonlyArray<string>;
    monsters: ReadonlyArray<Sdk.Monster>;
    monster: Sdk.Monster | null;
    monsterAvailable: boolean;
    monsterDrops: ReadonlyArray<Sdk.Drop> | null;
    setSpawnPoint: boolean;
    mapItem: boolean;
    loadSwf: boolean;
    reload: boolean;
  };
  combat: {
    target: Sdk.Target | null;
    hasTarget: boolean;
    attack: boolean;
    useSkill: boolean;
    canUseSkill: boolean;
    skillCooldown: number;
    cancelTarget: null;
    cancelAutoAttack: null;
    exit: boolean;
    kill: boolean;
    hunt: Sdk.Monster | null;
    farm: "held" | "gone" | "noRoom" | "capped" | "interrupted";
  };
  inventory: {
    items: ReadonlyArray<Sdk.Item>;
    item: Sdk.Item | null;
    quantity: number;
    contains: boolean;
    equipped: boolean;
    slots: number;
    usedSlots: number;
    availableSlots: number;
    equip: boolean;
    equipByEnhancement: boolean;
    unequip: boolean;
    wear: boolean;
    use: boolean;
  };
  tempInventory: {
    items: ReadonlyArray<Sdk.TempItem>;
    item: Sdk.TempItem | null;
    quantity: number;
    contains: boolean;
  };
  bank: {
    load: boolean;
    items: ReadonlyArray<Sdk.Item>;
    item: Sdk.Item | null;
    quantity: number;
    contains: boolean;
    slots: number;
    usedSlots: number;
    availableSlots: number;
    isOpen: boolean;
    open: boolean;
    deposit: boolean;
    withdraw: boolean;
    swap: boolean;
  };
  house: {
    items: ReadonlyArray<Sdk.Item>;
    item: Sdk.Item | null;
    quantity: number;
    contains: boolean;
    slots: number;
    usedSlots: number;
    availableSlots: number;
  };
  items: { contains: boolean; ensure: "held" | "missing" | "stuck" };
  quests: {
    get: Sdk.Quest | null;
    loadBatch: ReadonlyArray<boolean>;
    accepted: ReadonlyArray<Sdk.Quest>;
    inProgress: boolean;
    available: boolean;
    canComplete: boolean;
    maxTurnIns: number;
    accept: boolean;
    acceptBatch: ReadonlyArray<boolean>;
    complete: boolean;
    abandon: boolean;
    history: { readonly completed: boolean; readonly onCooldown: boolean } | null;
    fakeComplete: boolean;
  };
  drops: {
    items: ReadonlyArray<Sdk.Item>;
    item: Sdk.Item | null;
    contains: boolean;
    accept: boolean;
    reject: boolean;
  };
  shops: {
    load: boolean;
    loadHairShop: boolean;
    current: Sdk.Shop | null;
    items: ReadonlyArray<Sdk.ShopItem>;
    item: Sdk.ShopItem | null;
    isOpen: boolean;
    close: boolean;
    canBuy: boolean;
    maxBuyQuantity: number;
    buy: boolean;
    sell: boolean;
    enhanceItem: boolean;
  };
  packets: { subscribe: null; sendToServer: boolean; sendToClient: boolean };
  events: { subscribe: null };
  feeds: { next: Sdk.Json; close: null };
  flash: { get: Sdk.Json; getStatic: Sdk.Json; isNull: boolean; set: null; call: Sdk.Json };
  fs: {
    read:
      | ({ readonly ok: true } & { readonly value: string | null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    readChunk:
      | ({ readonly ok: true } & { readonly value: import("./fs.ts").Chunk | null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    snapshot:
      | ({ readonly ok: true } & {
          readonly value: { readonly text: string; readonly version: string } | null;
        })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    create:
      | ({ readonly ok: true } & { readonly value: boolean })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    commit:
      | ({ readonly ok: true } & { readonly value: boolean })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    write:
      | ({ readonly ok: true } & { readonly value: null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    append:
      | ({ readonly ok: true } & { readonly value: null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    list:
      | ({ readonly ok: true } & { readonly value: ReadonlyArray<import("./fs.ts").Entry> })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    stat:
      | ({ readonly ok: true } & { readonly value: import("./fs.ts").Entry | null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    remove:
      | ({ readonly ok: true } & { readonly value: null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
  };
  fileWatch: {
    open:
      | ({ readonly ok: true } & { readonly value: import("./fs.ts").Entry | null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    next:
      | ({ readonly ok: true } & { readonly value: import("./fs.ts").Entry | null })
      | {
          readonly ok: false;
          readonly reason:
            | "invalidPath"
            | "notFile"
            | "notFolder"
            | "folderNotEmpty"
            | "tooLarge"
            | "tooManyEntries"
            | "invalidUtf8"
            | "denied"
            | "io";
          readonly message: string;
        };
    close: null;
  };
  http:
    | ({ readonly ok: true } & Omit<import("./http.ts").Response, "ok">)
    | {
        readonly ok: false;
        readonly reason: "invalidRequest" | "timeout" | "tooLarge" | "network";
        readonly message: string;
      };
  script: { beep: null };
  session: {
    all: ReadonlyArray<Sdk.SessionStatus>;
    get: Sdk.SessionStatus | null;
    watch: { readonly version: number; readonly status: Sdk.SessionStatus | null };
  };
};

export type WireArgs = {
  army:
    | [op: "start", args: { name: string; timeoutMs?: number | null | undefined }]
    | [op: "sync", args: { label: string; timeoutMs?: number | null | undefined }]
    | [op: "gather", args: { label: string; value: Json; timeoutMs?: number | null | undefined }]
    | [op: "until", args: { label: string; done: boolean }]
    | [op: "report", args: { done: boolean }]
    | [op: "settle", args?: { timeoutMs?: number | null | undefined }]
    | [op: "gear", args: { name: string }]
    | [op: "rotate", args: { label: string; players: ReadonlyArray<number> }]
    | [op: "turn", args: { label: string; acted?: boolean | null | undefined }]
    | [op: "leave", args: { label: string }]
    | [
        op: "loopTaunt",
        args: { plan: ReadonlyArray<ReadonlyArray<Target>>; timeoutMs?: number | null | undefined },
      ]
    | [op: "tauntTurn", args?: { answered?: Answered | null | undefined }]
    | [op: "tauntLeave"];
  auth:
    | [op: "loggedIn"]
    | [op: "username"]
    | [op: "server"]
    | [op: "servers"]
    | [op: "login"]
    | [op: "connect", args: { server: string }]
    | [op: "logout"];
  autoRelogin:
    | [op: "get"]
    | [
        op: "update",
        args?: {
          enabled?: boolean | null | undefined;
          server?: string | null | undefined;
          delaySeconds?: number | null | undefined;
          retries?: number | null | undefined;
          backoffSeconds?: number | null | undefined;
          backoffCapSeconds?: number | null | undefined;
        },
      ];
  settings:
    | [op: "get"]
    | [
        op: "update",
        args?: {
          temporary?: boolean | undefined;
          infiniteRange?: boolean | null | undefined;
          provokeCell?: boolean | null | undefined;
          enemyMagnet?: boolean | null | undefined;
          skipCutscenes?: boolean | null | undefined;
          hidePlayers?: boolean | null | undefined;
          rendering?: RenderingMode | null | undefined;
          animations?: boolean | null | undefined;
          collisions?: boolean | null | undefined;
          ads?: boolean | null | undefined;
          walkSpeed?: number | null | undefined;
          frameRate?: number | null | undefined;
          customName?: string | null | undefined;
          customGuild?: string | null | undefined;
          antiCounter?: boolean | null | undefined;
          antiAfk?: boolean | null | undefined;
          autoZone?: boolean | null | undefined;
        },
      ];
  scriptOptions:
    | [op: "get"]
    | [
        op: "update",
        args?: {
          safeStartStop?: boolean | null | undefined;
          restartAfterReconnect?: boolean | null | undefined;
          rooms?: Rooms | null | undefined;
          stalled?: RulePatch | null | undefined;
          every?: RulePatch | null | undefined;
        },
      ];
  questRegistry:
    | [op: "register", args: { quests: ReadonlyArray<Registered>; temporary?: boolean | undefined }]
    | [op: "unregister", args: { questIds: ReadonlyArray<number> }]
    | [op: "unregisterAll"]
    | [op: "registered"]
    | [op: "config"]
    | [
        op: "configure",
        args?: {
          temporary?: boolean | undefined;
          enabled?: boolean | null | undefined;
          acceptRewards?: boolean | null | undefined;
          acceptRequirements?: boolean | null | undefined;
        },
      ];
  dropRegistry:
    | [op: "register", args: { items: ReadonlyArray<ItemQuery>; temporary?: boolean | undefined }]
    | [op: "unregister", args: { items: ReadonlyArray<ItemQuery> }]
    | [op: "unregisterAll"]
    | [op: "registered"]
    | [op: "config"]
    | [
        op: "configure",
        args?: {
          temporary?: boolean | undefined;
          enabled?: boolean | null | undefined;
          acceptAc?: boolean | null | undefined;
          acceptAcMemberOnly?: boolean | null | undefined;
          acceptNonAc?: boolean | null | undefined;
          acceptNonAcMemberOnly?: boolean | null | undefined;
          rejectOthers?: boolean | null | undefined;
        },
      ];
  boostRegistry:
    | [op: "register", args: { items: ReadonlyArray<ItemQuery>; temporary?: boolean | undefined }]
    | [op: "unregister", args: { items: ReadonlyArray<ItemQuery> }]
    | [op: "unregisterAll"]
    | [op: "registered"]
    | [op: "config"]
    | [
        op: "configure",
        args?: { temporary?: boolean | undefined; enabled?: boolean | null | undefined },
      ];
  player:
    | [op: "ready"]
    | [op: "map"]
    | [op: "cell"]
    | [op: "pad"]
    | [op: "hp"]
    | [op: "maxHp"]
    | [op: "mp"]
    | [op: "maxMp"]
    | [op: "level"]
    | [op: "gold"]
    | [op: "acs"]
    | [op: "state"]
    | [op: "waitForCombatExit", args?: { timeoutMs?: number | null | undefined }]
    | [op: "alive"]
    | [op: "position"]
    | [op: "className"]
    | [op: "userId"]
    | [op: "charId"]
    | [op: "member"]
    | [op: "afk"]
    | [op: "factions"]
    | [op: "faction", args: { query: FactionQuery }]
    | [op: "factionRank", args: { query: FactionQuery }]
    | [op: "factionRep", args: { query: FactionQuery }]
    | [op: "hasBoost", args: { kind: Boost }]
    | [
        op: "joinMap",
        args: {
          map: string;
          cell?: string | null | undefined;
          pad?: string | null | undefined;
          rooms?: Rooms | null | undefined;
        },
      ]
    | [op: "jumpToCell", args: { cell: string; pad?: string | null | undefined }]
    | [op: "goToPlayer", args: { username: string }]
    | [op: "walkTo", args: { x: number; y: number; speed?: number | undefined }]
    | [op: "rest", args?: { untilFull?: boolean | null | undefined }]
    | [op: "outfits"]
    | [op: "auras"]
    | [op: "aura", args: { name: string }]
    | [op: "hasAura", args: { name: string }]
    | [op: "equipOutfit", args: { name: string; keepColors?: boolean | null | undefined }]
    | [op: "wearOutfit", args: { name: string; keepColors?: boolean | null | undefined }];
  follow: [op: "start", args: { username: string }] | [op: "next"] | [op: "stop"];
  players: [op: "all"] | [op: "get", args: { username: string }];
  world:
    | [op: "areaId"]
    | [op: "roomNumber"]
    | [op: "cells"]
    | [op: "cellPads"]
    | [op: "monsters", args?: { cell?: string | null | undefined }]
    | [op: "monster", args: { query: MonsterQuery }]
    | [op: "monsterAvailable", args: { query: MonsterQuery }]
    | [op: "monsterDrops", args: { query: MonsterQuery }]
    | [
        op: "setSpawnPoint",
        args?: { cell?: string | null | undefined; pad?: string | null | undefined },
      ]
    | [op: "mapItem", args: { itemId: number }]
    | [op: "loadSwf", args: { swf: string }]
    | [op: "reload"];
  combat:
    | [op: "target"]
    | [op: "hasTarget"]
    | [op: "attack", args: { query: MonsterQuery }]
    | [
        op: "useSkill",
        args: {
          skill: Skill;
          target?: MonsterQuery | undefined;
          force?: boolean | null | undefined;
          waitUntilReady?: boolean | null | undefined;
        },
      ]
    | [op: "canUseSkill", args: { skill: Skill }]
    | [op: "skillCooldown", args: { skill: Skill }]
    | [op: "cancelTarget"]
    | [op: "cancelAutoAttack"]
    | [op: "exit"]
    | [
        op: "kill",
        args: {
          query: MonsterQuery;
          skills?: ReadonlyArray<Skill> | null | undefined;
          skillIntervalMs?: number | null | undefined;
          targetPriority?: ReadonlyArray<MonsterQuery> | null | undefined;
          profile?: string | Profile | null | undefined;
        },
      ]
    | [op: "hunt", args: { query: MonsterQuery; preferMostMatches?: boolean | null | undefined }]
    | [
        op: "farm",
        args: {
          monster: MonsterQuery;
          item: ItemQuery;
          quantity?: number | undefined;
          stayInCell?: boolean | null | undefined;
          preferMostMatches?: boolean | null | undefined;
          skills?: ReadonlyArray<Skill> | null | undefined;
          skillIntervalMs?: number | null | undefined;
          targetPriority?: ReadonlyArray<MonsterQuery> | null | undefined;
          profile?: string | Profile | null | undefined;
        },
      ];
  inventory:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | undefined }]
    | [op: "equipped", args: { query: ItemQuery }]
    | [op: "slots"]
    | [op: "usedSlots", args?: { pool?: Pool | null | undefined }]
    | [op: "availableSlots", args?: { pool?: Pool | null | undefined }]
    | [op: "equip", args: { query: ItemQuery; wear?: boolean | null | undefined }]
    | [
        op: "equipByEnhancement",
        args: {
          enhancement: string;
          special?: string | null | undefined;
          slot?: Slot | null | undefined;
          wear?: boolean | null | undefined;
        },
      ]
    | [op: "unequip", args: { query: ItemQuery }]
    | [op: "wear", args: { query: ItemQuery }]
    | [op: "use", args: { query: ItemQuery }];
  tempInventory:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | undefined }];
  bank:
    | [op: "load"]
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | undefined }]
    | [op: "slots"]
    | [op: "usedSlots"]
    | [op: "availableSlots"]
    | [op: "isOpen"]
    | [op: "open"]
    | [op: "deposit", args: { query: ItemQuery }]
    | [op: "withdraw", args: { query: ItemQuery }]
    | [op: "swap", args: { inventoryQuery: ItemQuery; bankQuery: ItemQuery }];
  house:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | undefined }]
    | [op: "slots"]
    | [op: "usedSlots"]
    | [op: "availableSlots"];
  items:
    | [op: "contains", args: { query: ItemQuery; quantity?: number | undefined }]
    | [op: "ensure", args: { query: ItemQuery; quantity?: number | undefined }];
  quests:
    | [op: "get", args: { questId: number; silent?: boolean | null | undefined }]
    | [
        op: "loadBatch",
        args: { questIds: ReadonlyArray<number>; silent?: boolean | null | undefined },
      ]
    | [op: "accepted"]
    | [op: "inProgress", args: { questId: number }]
    | [op: "available", args: { questId: number }]
    | [op: "canComplete", args: { questId: number }]
    | [op: "maxTurnIns", args: { questId: number }]
    | [op: "accept", args: { questId: number; silent?: boolean | null | undefined }]
    | [
        op: "acceptBatch",
        args: { questIds: ReadonlyArray<number>; silent?: boolean | null | undefined },
      ]
    | [
        op: "complete",
        args: { questId: number; turnIns?: number | undefined; rewardItemId?: number | undefined },
      ]
    | [op: "abandon", args: { questId: number }]
    | [op: "history", args: { questId: number; silent?: boolean | null | undefined }]
    | [op: "fakeComplete", args: { questId: number; silent?: boolean | null | undefined }];
  drops:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [
        op: "contains",
        args?: { query?: ItemQuery | null | undefined; quantity?: number | undefined },
      ]
    | [op: "accept", args: { query: ItemQuery }]
    | [op: "reject", args: { query: ItemQuery }];
  shops:
    | [op: "load", args: { shopId: number }]
    | [op: "loadHairShop", args: { shopId: number }]
    | [op: "current"]
    | [op: "items"]
    | [op: "item", args: { query: ShopItemQuery }]
    | [op: "isOpen", args?: { shopId?: number | undefined }]
    | [op: "close", args?: { shopId?: number | undefined }]
    | [op: "canBuy", args: { query: ShopItemQuery; quantity?: number | undefined }]
    | [op: "maxBuyQuantity", args: { query: ShopItemQuery }]
    | [op: "buy", args: { query: ShopItemQuery; quantity?: number | undefined }]
    | [op: "sell", args: { query: ItemQuery; quantity?: number | undefined }]
    | [
        op: "enhanceItem",
        args: { query: ItemQuery; enhancement: string; special?: string | null | undefined },
      ];
  packets:
    | [
        op: "subscribe",
        args: {
          id: number;
          from?: Sender | null | undefined;
          cmds?: ReadonlyArray<string> | null | undefined;
        },
      ]
    | [op: "sendToServer", args: { packet: string }]
    | [op: "sendToClient", args: { data: Readonly<Record<string, Json>> }];
  events: [op: "subscribe", args: { id: number; filter: WireFilter }];
  feeds: [op: "next", args: { id: number }] | [op: "close", args: { id: number }];
  flash:
    | [op: "get", args: { path: string }]
    | [op: "getStatic", args: { path: string }]
    | [op: "isNull", args: { path: string }]
    | [op: "set", args: { path: string; value: Json }]
    | [op: "call", args: { path: string; args: ReadonlyArray<Json> }];
  fs:
    | [op: "read", args: { path: string }]
    | [op: "readChunk", args: { path: string; offset: number; maxBytes: number }]
    | [op: "snapshot", args: { path: string }]
    | [op: "create", args: { path: string; text: string }]
    | [op: "commit", args: { path: string; text: string; version?: string | null | undefined }]
    | [op: "write", args: { path: string; text: string }]
    | [op: "append", args: { path: string; text: string }]
    | [op: "list", args?: { path?: string | null | undefined }]
    | [op: "stat", args: { path: string }]
    | [op: "remove", args: { path: string }];
  fileWatch:
    | [op: "open", args: { id: number; path: string }]
    | [op: "next", args: { id: number }]
    | [op: "close", args: { id: number }];
  http: {
    domain: "http";
    url: string;
    method?: Method | undefined;
    headers?: Readonly<Record<string, string>> | undefined;
    body?: string | null | undefined;
    timeoutMs?: number | null | undefined;
  };
  script: [op: "beep", args: { times: number }];
  session:
    | [op: "all"]
    | [op: "get", args: { username: string }]
    | [op: "watch", args: { username: string; after?: number | null | undefined }];
};
