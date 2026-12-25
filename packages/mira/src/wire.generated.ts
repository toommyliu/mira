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
    write: { path: "scalar", text: "scalar" },
    append: { path: "scalar", text: "scalar" },
    list: { path: "scalar" },
    stat: { path: "scalar" },
    remove: { path: "scalar" },
  },
  script: { beep: { times: "scalar" } },
  session: { get: { username: "scalar" }, watch: { username: "scalar", after: "scalar" } },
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
    | [op: "walkTo", args: { x: number; y: number; speed?: number | null | undefined }]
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
          quantity?: number | null | undefined;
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
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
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
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }];
  bank:
    | [op: "load"]
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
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
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
    | [op: "slots"]
    | [op: "usedSlots"]
    | [op: "availableSlots"];
  items:
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
    | [op: "ensure", args: { query: ItemQuery; quantity?: number | null | undefined }];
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
        args: {
          questId: number;
          turnIns?: number | undefined;
          rewardItemId?: number | null | undefined;
        },
      ]
    | [op: "abandon", args: { questId: number }]
    | [op: "history", args: { questId: number; silent?: boolean | null | undefined }]
    | [op: "fakeComplete", args: { questId: number; silent?: boolean | null | undefined }];
  drops:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [
        op: "contains",
        args?: { query?: ItemQuery | null | undefined; quantity?: number | null | undefined },
      ]
    | [op: "accept", args: { query: ItemQuery }]
    | [op: "reject", args: { query: ItemQuery }];
  shops:
    | [op: "load", args: { shopId: number }]
    | [op: "loadHairShop", args: { shopId: number }]
    | [op: "current"]
    | [op: "items"]
    | [op: "item", args: { query: ShopItemQuery }]
    | [op: "isOpen", args?: { shopId?: number | null | undefined }]
    | [op: "close", args?: { shopId?: number | null | undefined }]
    | [op: "canBuy", args: { query: ShopItemQuery; quantity?: number | null | undefined }]
    | [op: "maxBuyQuantity", args: { query: ShopItemQuery }]
    | [op: "buy", args: { query: ShopItemQuery; quantity?: number | null | undefined }]
    | [op: "sell", args: { query: ItemQuery; quantity?: number | null | undefined }]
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
    | [op: "write", args: { path: string; text: string }]
    | [op: "append", args: { path: string; text: string }]
    | [op: "list", args?: { path?: string | null | undefined }]
    | [op: "stat", args: { path: string }]
    | [op: "remove", args: { path: string }];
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
