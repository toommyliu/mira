/** @module mira */
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Scope from "effect/Scope";

import { drive, type Yielded } from "./drive.ts";
import { millis } from "./duration.ts";
import { inputs } from "./inputs.ts";
import { snapshotJsonObject } from "./json.ts";
import { publishStatus } from "./native.ts";
import { background, exited, exiting, failed, stopping } from "./run.ts";
import { ask, callDomain } from "./call.ts";
import type { WireArgs } from "./wire.generated.ts";

export type { AbortEvent, AbortListener, AbortSignal } from "./abort.ts";

declare const console: { readonly warn: (message: string) => void };

const army = callDomain("army");
const auth = callDomain("auth");
const autoRelogin = callDomain("autoRelogin");
const scriptOptions = callDomain("scriptOptions");
const player = callDomain("player");
const players = callDomain("players");
const world = callDomain("world");
const combat = callDomain("combat");
const inventory = callDomain("inventory");
const tempInventory = callDomain("tempInventory");
const bank = callDomain("bank");
const house = callDomain("house");
const items = callDomain("items");
const quests = callDomain("quests");
const drops = callDomain("drops");
const questRegistry = callDomain("questRegistry");
const dropRegistry = callDomain("dropRegistry");
const boostRegistry = callDomain("boostRegistry");
const shops = callDomain("shops");
const packets = callDomain("packets");
const events = callDomain("events");
const settings = callDomain("settings");
const feeds = callDomain("feeds");
const session = callDomain("session");
const follow = callDomain("follow");
const flash = callDomain("flash");
const script = callDomain("script");

const wireItemQuery = (query: ItemQuery) =>
  typeof query === "string" ? query : { itemId: query.itemId };

const wireMonsterQuery = (query: MonsterQuery) =>
  typeof query === "string" ? query : { monMapId: query.monMapId };

const wireFactionQuery = (query: FactionQuery) =>
  typeof query === "string" ? query : { factionId: query.factionId };

function wireBound<T extends Amount>(bound: Bound<T>): Bound<T>;
function wireBound({ atMost, atLeast }: Bound<Amount>): Bound<Amount> {
  return atMost !== undefined ? { atMost } : { atLeast };
}

const wireCondition = (condition: Condition) => {
  const { type } = condition;
  switch (type) {
    case "hp":
      return { type, of: condition.of, ...wireBound(condition) };
    case "mp":
      return { type, ...wireBound(condition) };
    case "aura":
      return {
        type,
        on: condition.on,
        name: condition.name,
        measure: condition.measure,
        ...wireBound(condition),
      };
  }
};

const wirePriorityStep = ({ skill, when, pauseAfter }: PriorityStep) => ({
  skill,
  when: when?.map(wireCondition),
  pauseAfter: millis("pauseAfter", pauseAfter),
});

const wireProfile = (profile: Profile) => ({
  onCooldown: profile.onCooldown,
  triggers: profile.triggers?.map(({ includes, skill }) => ({ includes, skill })),
  priority: profile.priority?.map(wirePriorityStep),
  steps: profile.steps.map((step) => ({ ...wirePriorityStep(step), onCooldown: step.onCooldown })),
});

const wireKillOptions = ({ skills, skillInterval, targetPriority, profile }: KillOptions) => ({
  skills,
  skillIntervalMs: millis("skillInterval", skillInterval),
  targetPriority: targetPriority?.map(wireMonsterQuery),
  profile: typeof profile === "object" ? wireProfile(profile) : profile,
});

const wireQuestRegistration = (quest: QuestRegistration) =>
  typeof quest === "number"
    ? { questId: quest }
    : { questId: quest.questId, rewardItemId: quest.rewardItemId };

export type Server = {
  readonly name: string;
  readonly players: number;
  readonly maxPlayers: number;
  readonly online: boolean;
  readonly membersOnly: boolean;
};

export type ConnectResult =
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
        | "notReady"
        | "timedOut"
        | "other";
      readonly message: string;
    };

export const Auth = {
  isLoggedIn: () => auth<boolean>("loggedIn"),
  getUsername: () => auth<string | null>("username"),
  getServer: () => auth<string | null>("server"),
  getServers: () => auth<readonly Server[]>("servers"),
  /** Logs into the account, waiting out any temporary kick. */
  login: () => auth<boolean>("login"),
  /** Connects to a server by name (case-insensitive). */
  connect: (server: string) => auth<ConnectResult>("connect", { server }),
  logout: () => auth<void>("logout"),
};

export type AutoReloginSettings = {
  readonly enabled: boolean;
  /** Target server, or `null` to reconnect to the last server. */
  readonly server: string | null;
  /** Delay before reconnecting, in seconds (0–300). */
  readonly delaySeconds: number;
  /** Maximum reconnect attempts (0–10). */
  readonly retries: number;
  /** Initial backoff delay in seconds (1–600). */
  readonly backoffSeconds: number;
  /** Maximum backoff delay in seconds (`backoffSeconds`–600). */
  readonly backoffCapSeconds: number;
};

export const AutoRelogin = {
  get: () => autoRelogin<AutoReloginSettings>("get"),
  /** Updates this tab's auto-relogin settings, persisting after the script ends. */
  update: (patch: Partial<AutoReloginSettings>) =>
    autoRelogin<AutoReloginSettings>("update", {
      enabled: patch.enabled,
      server: patch.server,
      delaySeconds: patch.delaySeconds,
      retries: patch.retries,
      backoffSeconds: patch.backoffSeconds,
      backoffCapSeconds: patch.backoffCapSeconds,
    } satisfies Record<keyof AutoReloginSettings, unknown>),
};

export type State = "dead" | "idle" | "combat";
export type Position = { readonly x: number; readonly y: number };
/** Faction name (case-insensitive) or ID. */
export type FactionQuery = string | { readonly factionId: number };
export type Faction = {
  readonly factionId: number;
  readonly name: string;
  readonly rank: number;
  /** Total reputation across all ranks. */
  readonly rep: number;
};
export type Boost = "gold" | "xp" | "rep" | "classPoints";
export type BoostConfig = {
  /** Turning this off keeps existing registrations. */
  readonly enabled: boolean;
};
export type TemporaryOptions = {
  /**
   * Reverts this change when the script ends.
   * @defaultValue false
   */
  readonly temporary?: boolean;
};
export type CellOptions = { readonly cell?: string; readonly pad?: string };
export type PadOptions = { readonly pad?: string };
export type WalkOptions = { readonly speed?: number };
export type RestOptions = {
  /** Waits until HP and MP are full before returning. */
  readonly untilFull?: boolean;
};
export type OutfitOptions = { readonly keepColors?: boolean };
export type Aura = {
  readonly name: string;
  readonly value: number | string | null;
  readonly stack: number;
  readonly category: string | null;
  readonly icon: string | null;
  readonly persistent: boolean;
  /** Duration in seconds, or `0` for untimed auras. */
  readonly duration: number;
  /** Expiration timestamp in Unix milliseconds, or `null` for untimed auras. */
  readonly expiresAt: number | null;
};

const getFactionRank = (query: FactionQuery) =>
  player<number>("factionRank", { query: wireFactionQuery(query) });

export const Player = {
  /** @returns `true` once the world, character, and inventory are loaded. */
  isReady: () => player<boolean>("ready"),
  getMap: () => player<string | null>("map"),
  getCell: () => player<string | null>("cell"),
  getPad: () => player<string | null>("pad"),
  getPosition: () => player<Position | null>("position"),
  getHp: () => player<number>("hp"),
  getMaxHp: () => player<number>("maxHp"),
  getMp: () => player<number>("mp"),
  getMaxMp: () => player<number>("maxMp"),
  getState: () => player<State | null>("state"),
  isAlive: () => player<boolean>("alive"),
  getLevel: () => player<number>("level"),
  getGold: () => player<number>("gold"),
  getAcs: () => player<number>("acs"),
  getClassName: () => player<string | null>("className"),
  getUserId: () => player<number>("userId"),
  getCharId: () => player<number>("charId"),
  isMember: () => player<boolean>("member"),
  isAfk: () => player<boolean>("afk"),
  getAuras: () => player<readonly Aura[]>("auras"),
  getAura: (name: string) => player<Aura | null>("aura", { name }),
  hasAura: (name: string) => player<boolean>("hasAura", { name }),
  joinMap: (map: string, { cell, pad }: CellOptions = {}) =>
    player<boolean>("joinMap", { map, cell, pad }),
  jumpToCell: (cell: string, { pad }: PadOptions = {}) =>
    player<boolean>("jumpToCell", { cell, pad }),
  walkTo: (x: number, y: number, { speed }: WalkOptions = {}) =>
    player<boolean>("walkTo", { x, y, speed }),
  rest: ({ untilFull }: RestOptions = {}) => player<boolean>("rest", { untilFull }),
  /** Travels to a player on your server, including private rooms held by another Mira tab. */
  goToPlayer: (username: string) => player<boolean>("goToPlayer", { username }),
  /**
   * Follows a player in the background until stopped, including across servers if they are in
   * another Mira tab.
   * @returns A handle whose `stop()` ends following and waits for any pending move to finish.
   *
   * @example
   * ```ts
   * import { Player, Script } from "mira";
   *
   * export default function* () {
   *   const following = yield* Player.follow("Leader");
   *   yield* Script.sleep("10 minutes");
   *   yield* following.stop();
   *   yield* Player.joinMap("battleon");
   * }
   * ```
   */
  follow: (username: string): Effect.Effect<Following> => followPlayer(username),
  /** Automatic boost management. */
  boosts: {
    isActive: (kind: Boost) => player<boolean>("hasBoost", { kind }),
    /**
     * Registers boost items to use from your inventory in registration order whenever that boost
     * type is inactive.
     */
    register: (items: readonly ItemQuery[], options?: TemporaryOptions) =>
      boostRegistry<null>("register", {
        items: items.map(wireItemQuery),
        temporary: options?.temporary,
      }).pipe(Effect.asVoid),
    unregister: (items: readonly ItemQuery[]) =>
      boostRegistry<void>("unregister", { items: items.map(wireItemQuery) }),
    unregisterAll: () => boostRegistry<void>("unregisterAll"),
    getRegistered: () => boostRegistry<readonly ItemQuery[]>("registered"),
    getConfig: () => boostRegistry<BoostConfig>("config"),
    /** Updates boost settings for the session, or for this run with `{ temporary: true }`. */
    configure: ({ enabled }: Partial<BoostConfig>, options?: TemporaryOptions) =>
      boostRegistry<BoostConfig>("configure", {
        enabled,
        temporary: options?.temporary,
      } satisfies Record<keyof BoostConfig | "temporary", unknown>),
  },
  factions: {
    getAll: () => player<readonly Faction[]>("factions"),
    get: (query: FactionQuery) =>
      player<Faction | null>("faction", { query: wireFactionQuery(query) }),
    /** @returns The faction rank, or `0` if unlisted. */
    getRank: getFactionRank,
    /** @returns Total reputation across ranks, or `0` if unlisted. */
    getRep: (query: FactionQuery) =>
      player<number>("factionRep", { query: wireFactionQuery(query) }),
    /** Checks whether your rank in the faction is at least `rank` (defaults to `1`). */
    hasRank: (query: FactionQuery, rank = 1) =>
      Effect.map(getFactionRank(query), (current) => current > 0 && current >= rank),
  },
  outfits: {
    getNames: () => player<readonly string[]>("outfits"),
    /** Equips an outfit, withdrawing banked pieces first and aborting if any withdrawal fails. */
    equip: (name: string, { keepColors }: OutfitOptions = {}) =>
      player<boolean>("equipOutfit", { name, keepColors }),
    /** Applies an outfit's appearance without changing equipped stats. */
    wear: (name: string, { keepColors }: OutfitOptions = {}) =>
      player<boolean>("wearOutfit", { name, keepColors }),
  },
};

/** Use `"*"` for any monster or `monMapId` for a specific spawn. */
export type MonsterQuery = string | { readonly monMapId: number };
export type Monster = {
  readonly monMapId: number;
  readonly monsterId: number;
  readonly name: string;
  readonly race: string;
  readonly cell: string;
  readonly hp: number;
  readonly maxHp: number;
  readonly level: number;
  readonly state: State | null;
  readonly aggressive: boolean;
  readonly auras: readonly Aura[];
};
export type Drop = {
  readonly itemId: number;
  readonly name: string;
  readonly quantity: number;
  readonly rate: number | null;
  readonly boostedRate: number | null;
  readonly eventDrop: boolean;
  readonly questGated: boolean;
  readonly requiredQuestIds: readonly number[];
};
export type MonsterOptions = { readonly cell?: string };

export const World = {
  getAreaId: () => world<number>("areaId"),
  getRoomNumber: () => world<number | null>("roomNumber"),
  getCells: () => world<readonly string[]>("cells"),
  getCellPads: () => world<readonly string[]>("cellPads"),
  getMonsters: ({ cell }: MonsterOptions = {}) => world<readonly Monster[]>("monsters", { cell }),
  /** Finds a monster by query, preferring one in your current cell. */
  getMonster: (query: MonsterQuery) =>
    world<Monster | null>("monster", { query: wireMonsterQuery(query) }),
  isMonsterAvailable: (query: MonsterQuery) =>
    world<boolean>("monsterAvailable", { query: wireMonsterQuery(query) }),
  /** Lists drop data for a monster in your current cell. */
  getMonsterDrops: (query: MonsterQuery) =>
    world<readonly Drop[] | null>("monsterDrops", { query: wireMonsterQuery(query) }),
  setSpawnPoint: ({ cell, pad }: CellOptions = {}) =>
    world<boolean>("setSpawnPoint", { cell, pad }),
  getMapItem: (itemId: number) => world<boolean>("mapItem", { itemId }),
  loadSwf: (swf: string) => world<boolean>("loadSwf", { swf }),
  reload: () => world<boolean>("reload"),
};

/** Slot 0 is auto attack, 1–4 are class skills, and 5 is the equipped consumable. */
export type Skill = 0 | 1 | 2 | 3 | 4 | 5;
export type RoomPlayer = {
  readonly name: string;
  readonly username: string;
  readonly userId: number;
  readonly position: Position | null;
  readonly cell: string;
  readonly pad: string;
  readonly hp: number;
  readonly maxHp: number;
  readonly mp: number;
  readonly maxMp: number;
  readonly level: number;
  readonly state: State | null;
  readonly afk: boolean;
  readonly auras: readonly Aura[];
};
export type Target =
  | ({ readonly type: "monster" } & Monster)
  | ({ readonly type: "player" } & RoomPlayer);
export type SkillOptions = {
  readonly target?: MonsterQuery;
  /** Attempts the cast without approaching or requiring a live enemy. */
  readonly force?: boolean;
  /** Waits for both the skill and global cooldowns before casting. */
  readonly waitUntilReady?: boolean;
};
type Digit = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9;
/** Whole points or a whole percentage of the maximum. */
export type Amount = number | `${Digit}%` | `${Exclude<Digit, 0>}${Digit}%` | "100%";
export type TimeUnit =
  | "milli"
  | "millis"
  | "second"
  | "seconds"
  | "minute"
  | "minutes"
  | "hour"
  | "hours"
  | "day"
  | "days"
  | "week"
  | "weeks";
/** Milliseconds as a number, or a string such as `"500 millis"` or `"2 minutes"`. */
export type Duration = number | `${number} ${TimeUnit}`;
export type Bound<T> =
  | { readonly atMost: T; readonly atLeast?: never }
  | { readonly atLeast: T; readonly atMost?: never };
export type Condition =
  | ({ readonly type: "hp"; readonly of: "me" | "anyAlly" } & Bound<Amount>)
  | ({ readonly type: "mp" } & Bound<Amount>)
  | ({
      readonly type: "aura";
      readonly on: "me" | "target";
      readonly name: string;
      /**
       * A missing aura counts as `0`.
       * @defaultValue "stacks"
       */
      readonly measure?: "stacks" | "value";
    } & Bound<number>);
export type Trigger = {
  /** Substring matched against combat and server messages, ignoring case and extra spaces. */
  readonly includes: string;
  readonly skill: Skill;
};
export type PriorityStep = {
  readonly skill: Skill;
  /** Conditions that must all pass before casting. */
  readonly when?: readonly Condition[];
  /** Pauses priority and rotation skills after casting without blocking triggers. */
  readonly pauseAfter?: Duration;
};
export type Step = PriorityStep & { readonly onCooldown?: "skip" | "wait" };
export type Profile = {
  /** Whether to skip a step on cooldown or wait for it to come up. */
  readonly onCooldown: "skip" | "wait";
  /** Checked before priority skills and rotation steps. */
  readonly triggers?: readonly Trigger[];
  /** Checked in order before the rotation; the first ready match casts. */
  readonly priority?: readonly PriorityStep[];
  readonly steps: readonly Step[];
};

export type KillOptions = {
  /**
   * Delay between skill attempts (minimum 50 ms).
   * @defaultValue 200 millis
   */
  readonly skillInterval?: Duration;
  /** Preferred targets to switch to while waiting for the original target to die. */
  readonly targetPriority?: readonly MonsterQuery[];
} & (
  | {
      /**
       * Skills to cycle through, skipping any on cooldown.
       * @defaultValue [1, 2, 3, 4]
       */
      readonly skills?: readonly Skill[];
      readonly profile?: never;
    }
  | {
      /** Saved profile name or inline rotation; edits to a saved profile apply mid-fight. */
      readonly profile: string | Profile;
      readonly skills?: never;
    }
);

export type HuntOptions = {
  /** Prefers the cell with the most live matches, breaking ties in favor of your current cell. */
  readonly preferMostMatches?: boolean;
};

export type FarmOptions = KillOptions &
  (
    | {
        readonly stayInCell?: false;
        /** Prefers the cell with the most live matches, breaking ties in favor of your current cell. */
        readonly preferMostMatches?: boolean;
      }
    | {
        /** Stays in the starting cell, returning to it after respawning. */
        readonly stayInCell: true;
        readonly preferMostMatches?: never;
      }
  );

/** Look up players in your room. */
export const Players = {
  getAll: () => players<readonly RoomPlayer[]>("all"),
  get: (username: string) => players<RoomPlayer | null>("get", { username }),
};

export const Combat = {
  getTarget: () => combat<Target | null>("target"),
  /** @returns `true` if a living enemy (including a hostile PvP player) is targeted. */
  hasTarget: () => combat<boolean>("hasTarget"),
  attack: (query: MonsterQuery) => combat<boolean>("attack", { query: wireMonsterQuery(query) }),
  useSkill: (skill: Skill, { target, force, waitUntilReady }: SkillOptions = {}) =>
    combat<boolean>("useSkill", {
      skill,
      target: target === undefined ? undefined : wireMonsterQuery(target),
      force,
      waitUntilReady,
    }),
  canUseSkill: (skill: Skill) => combat<boolean>("canUseSkill", { skill }),
  /** @returns Remaining cooldown in milliseconds, including the global cooldown. */
  getSkillCooldown: (skill: Skill) => combat<number>("skillCooldown", { skill }),
  cancelTarget: () => combat<void>("cancelTarget"),
  cancelAutoAttack: () => combat<void>("cancelAutoAttack"),
  /**
   * Leaves combat, changing cells if needed.
   * @returns `false` if still in combat after 10 seconds.
   */
  exit: () => combat<boolean>("exit"),
  /**
   * Fights a matching monster in your current cell, waiting for respawns if needed.
   * @returns `false` if interrupted or no matching monster exists in the cell.
   */
  kill: (query: MonsterQuery, options: KillOptions = {}) =>
    combat<boolean>(() => [
      "kill",
      { query: wireMonsterQuery(query), ...wireKillOptions(options) },
    ]),
  /**
   * Moves to a matching monster on this map without attacking, waiting if all matches are dead.
   * @returns The matching monster, or `null` if none exists or can't be reached.
   *
   * @example
   * ```ts
   * import { Combat } from "mira";
   *
   * export default function* () {
   *   const prey = yield* Combat.hunt("Frogzard", { preferMostMatches: true });
   *   if (prey) yield* Combat.kill({ monMapId: prey.monMapId });
   * }
   * ```
   */
  hunt: (query: MonsterQuery, { preferMostMatches }: HuntOptions = {}) =>
    combat<Monster | null>("hunt", { query: wireMonsterQuery(query), preferMostMatches }),
  /**
   * Withdraws banked copies of `item` and farms the remaining quantity across the map.
   * @returns `true` once you hold the requested quantity.
   *
   * @example
   * ```ts
   * import { Combat, Player } from "mira";
   *
   * export default function* () {
   *   if (!(yield* Player.joinMap("battleunderb"))) return;
   *   yield* Combat.farm("Skeleton Warrior", { name: "Bone Dust", quantity: 10 });
   * }
   * ```
   */
  farm: (monster: MonsterQuery, item: ItemAmount, options: FarmOptions = {}) => {
    const { query, quantity = 1 } = itemAmount(item);
    const { stayInCell, preferMostMatches } = options;
    return Effect.map(
      combat<"held" | "gone" | "noRoom" | "capped" | "interrupted">(() => [
        "farm",
        {
          monster: wireMonsterQuery(monster),
          item: query,
          quantity,
          stayInCell,
          preferMostMatches,
          ...wireKillOptions(options),
        },
      ]),
      (outcome) => {
        if (outcome === "gone") {
          const prey = typeof monster === "string" ? monster : `Monster #${monster.monMapId}`;
          console.warn(`No ${prey} left ${stayInCell ? "in this cell" : "on this map"}.`);
        } else if (outcome === "noRoom") {
          console.warn(`${itemName(query)} couldn't be picked up. Check that there's room for it.`);
        } else if (outcome === "capped") {
          console.warn(`${itemName(query)} doesn't stack to ${quantity}.`);
        }
        return outcome === "held";
      },
    );
  },
};

type ContainsArgs = Extract<WireArgs["inventory"], ["contains", object]>[1];

const hasItemId = (item: Exclude<ItemAmount, string>): item is Exclude<ItemQuery, string> =>
  "itemId" in item && typeof item.itemId === "number";

const itemAmount = (item: ItemAmount, quantity?: number): ContainsArgs => {
  if (typeof item === "string") return { query: item, quantity };
  return {
    query: hasItemId(item) ? wireItemQuery(item) : item.name,
    quantity: quantity ?? item.quantity,
  };
};

const itemName = (query: ItemQuery) => (typeof query === "string" ? query : `Item ${query.itemId}`);

export type ItemQuery = string | { readonly itemId: number };
/**
 * An item name or object (including quest and shop requirements), defaulting to quantity `1`.
 * When both are present, `itemId` takes precedence over `name`, and an explicit quantity argument
 * overrides `quantity`.
 */
export type ItemAmount =
  | string
  | { readonly itemId: number; readonly quantity?: number }
  | { readonly name: string; readonly quantity?: number };
export type InventoryPool = "bag" | "misc";
export type ItemPool = InventoryPool | "class" | "house";
export type Enhancement = {
  readonly id: number;
  readonly level: number;
  readonly patternId: number | null;
  readonly procId: number | null;
  readonly dps: number | null;
  readonly range: number | null;
  readonly rarity: number | null;
};
export type DamageTarget =
  | "all"
  | "undead"
  | "human"
  | "chaos"
  | "dragonkin"
  | "orc"
  | "drakath"
  | "elemental";
export type GearBoost =
  | { readonly kind: "damage"; readonly against: DamageTarget; readonly percent: number }
  | { readonly kind: Boost; readonly percent: number };
export type Item = {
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
  readonly boosts: readonly GearBoost[];
  readonly file: string;
  readonly equipped: boolean;
  readonly wearable: boolean;
  readonly worn: boolean;
  readonly member: boolean;
  readonly coins: boolean;
  readonly pool: ItemPool;
  readonly classRank: number | null;
  readonly enhancement: Enhancement | null;
};
export type TempItem = {
  readonly itemId: number;
  readonly name: string;
  readonly quantity: number;
  readonly maxStack: number;
};
export type EquipOptions = {
  /** Also changes the visible appearance of the slot. */
  readonly wear?: boolean;
};
export type BasicEnhancement =
  | "fighter"
  | "thief"
  | "hybrid"
  | "wizard"
  | "healer"
  | "spellbreaker"
  | "lucky";
export type AweSpecial =
  | "spiral carve"
  | "awe blast"
  | "health vamp"
  | "mana vamp"
  | "powerword die";
export type ForgeWeaponSpecial =
  | "lacerate"
  | "smite"
  | "valiance"
  | "arcana's concerto"
  | "acheron"
  | "elysium"
  | "praxis"
  | "dauntless"
  | "ravenous";
export type ForgeHelm = "vim" | "examen" | "pneuma" | "anima" | "hearty";
export type ForgeCape = "absolution" | "avarice" | "vainglory" | "penitence" | "lament";
export type WeaponPair =
  | {
      readonly enhancement: Exclude<BasicEnhancement, "spellbreaker">;
      readonly special: AweSpecial;
    }
  | { readonly enhancement: "fighter"; readonly special: "dauntless" }
  | { readonly enhancement: "wizard"; readonly special: "elysium" }
  | { readonly enhancement: "depths"; readonly special: "acheron" };
export type HelmPair =
  | { readonly enhancement: "vim" | "examen"; readonly special: "ether" }
  | { readonly enhancement: "pneuma" | "anima"; readonly special: "clairvoyance" }
  | { readonly enhancement: "grimskull"; readonly special: "hearty" };
/**
 * Matches the enhancement labels shown in your inventory. Unique Forge traits such as `"vim"` or
 * `"valiance"` can be passed on their own (`{ enhancement: "valiance" }` and
 * `{ enhancement: "forge", special: "valiance" }` are equivalent), while plain `"forge"` selects
 * a Forge enhancement with no special.
 */
export type EnhancementSelector =
  | {
      readonly enhancement: BasicEnhancement | "forge" | ForgeWeaponSpecial | ForgeHelm | ForgeCape;
      readonly special?: never;
    }
  | { readonly enhancement: "forge"; readonly special: ForgeWeaponSpecial | ForgeHelm | ForgeCape }
  | WeaponPair
  | HelmPair;
export type EnhancementSlot = "weapon" | "class" | "helm" | "cape";
export type EquipEnhancementSelector =
  | {
      readonly enhancement: BasicEnhancement;
      readonly special?: never;
      readonly slot?: EnhancementSlot;
    }
  | {
      readonly enhancement: "forge";
      readonly special?: never;
      readonly slot: Exclude<EnhancementSlot, "class">;
    }
  | {
      readonly enhancement: BasicEnhancement | "forge" | ForgeWeaponSpecial;
      readonly special?: never;
      readonly slot: "weapon";
    }
  | { readonly enhancement: "forge"; readonly special: ForgeWeaponSpecial; readonly slot: "weapon" }
  | (WeaponPair & { readonly slot: "weapon" })
  | {
      readonly enhancement: BasicEnhancement | "forge" | ForgeHelm;
      readonly special?: never;
      readonly slot: "helm";
    }
  | { readonly enhancement: "forge"; readonly special: ForgeHelm; readonly slot: "helm" }
  | (HelmPair & { readonly slot: "helm" })
  | {
      readonly enhancement: BasicEnhancement | "forge" | ForgeCape;
      readonly special?: never;
      readonly slot: "cape";
    }
  | { readonly enhancement: "forge"; readonly special: ForgeCape; readonly slot: "cape" }
  | {
      readonly enhancement: BasicEnhancement | ForgeWeaponSpecial | ForgeHelm | ForgeCape;
      readonly special?: never;
      readonly slot?: never;
    }
  | (Exclude<EnhancementSelector, { readonly special?: never }> & { readonly slot?: never });

export const Inventory = {
  getItems: () => inventory<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => inventory<Item | null>("item", { query: wireItemQuery(query) }),
  getQuantity: (query: ItemQuery) => inventory<number>("quantity", { query: wireItemQuery(query) }),
  contains: (item: ItemAmount, quantity?: number) =>
    inventory<boolean>("contains", itemAmount(item, quantity)),
  isEquipped: (query: ItemQuery) => inventory<boolean>("equipped", { query: wireItemQuery(query) }),
  /** Capacity of each inventory pool. */
  getSlots: () => inventory<number>("slots"),
  getUsedSlots: (pool: InventoryPool = "bag") => inventory<number>("usedSlots", { pool }),
  getAvailableSlots: (pool: InventoryPool = "bag") => inventory<number>("availableSlots", { pool }),
  equip: (query: ItemQuery, options: EquipOptions = {}) =>
    inventory<boolean>("equip", { query: wireItemQuery(query), wear: options.wear }),
  /**
   * Equips the highest-level matching item in your inventory.
   *
   * @example
   * ```ts
   * import { Inventory } from "mira";
   *
   * export default function* () {
   *   yield* Inventory.equipByEnhancement({ enhancement: "forge", slot: "helm" });
   *   yield* Inventory.equipByEnhancement({ enhancement: "lucky", special: "spiral carve" });
   * }
   * ```
   */
  equipByEnhancement: (selector: EquipEnhancementSelector, options: EquipOptions = {}) =>
    inventory<boolean>("equipByEnhancement", {
      enhancement: selector.enhancement,
      special: selector.special,
      slot: selector.slot,
      wear: options.wear,
    }),
  unequip: (query: ItemQuery) => inventory<boolean>("unequip", { query: wireItemQuery(query) }),
  wear: (query: ItemQuery) => inventory<boolean>("wear", { query: wireItemQuery(query) }),
  use: (query: ItemQuery) => inventory<boolean>("use", { query: wireItemQuery(query) }),
};

export const TempInventory = {
  getItems: () => tempInventory<readonly TempItem[]>("items"),
  getItem: (query: ItemQuery) =>
    tempInventory<TempItem | null>("item", { query: wireItemQuery(query) }),
  getQuantity: (query: ItemQuery) =>
    tempInventory<number>("quantity", { query: wireItemQuery(query) }),
  contains: (item: ItemAmount, quantity?: number) =>
    tempInventory<boolean>("contains", itemAmount(item, quantity)),
};

const moveEach = (op: "deposit" | "withdraw", queries: readonly ItemQuery[]) =>
  Effect.forEach(queries, (query, index) => {
    const moved = bank<boolean>(op, { query: wireItemQuery(query) });
    return index === 0 ? moved : Effect.andThen(Effect.sleep("150 millis"), moved);
  });

export const Bank = {
  /** @deprecated Since 0.6.0. Use {@link Bank.open} before removal in 0.7.0. */
  load: () => bank<boolean>("load"),
  getItems: () => bank<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => bank<Item | null>("item", { query: wireItemQuery(query) }),
  getQuantity: (query: ItemQuery) => bank<number>("quantity", { query: wireItemQuery(query) }),
  contains: (item: ItemAmount, quantity?: number) =>
    bank<boolean>("contains", itemAmount(item, quantity)),
  /** Bank slot capacity (AC items don't count toward it). */
  getSlots: () => bank<number>("slots"),
  getUsedSlots: () => bank<number>("usedSlots"),
  getAvailableSlots: () => bank<number>("availableSlots"),
  isOpen: () => bank<boolean>("isOpen"),
  open: () => bank<boolean>("open"),
  deposit: (query: ItemQuery) => bank<boolean>("deposit", { query: wireItemQuery(query) }),
  withdraw: (query: ItemQuery) => bank<boolean>("withdraw", { query: wireItemQuery(query) }),
  /** @returns One boolean per query in order, continuing past individual failures. */
  depositBatch: (queries: readonly ItemQuery[]) => moveEach("deposit", queries),
  /** @returns One boolean per query in order, continuing past individual failures. */
  withdrawBatch: (queries: readonly ItemQuery[]) => moveEach("withdraw", queries),
  swap: (inventoryQuery: ItemQuery, bankQuery: ItemQuery) =>
    bank<boolean>("swap", {
      inventoryQuery: wireItemQuery(inventoryQuery),
      bankQuery: wireItemQuery(bankQuery),
    }),
};

export const House = {
  getItems: () => house<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => house<Item | null>("item", { query: wireItemQuery(query) }),
  getQuantity: (query: ItemQuery) => house<number>("quantity", { query: wireItemQuery(query) }),
  contains: (item: ItemAmount, quantity?: number) =>
    house<boolean>("contains", itemAmount(item, quantity)),
  getSlots: () => house<number>("slots"),
  getUsedSlots: () => house<number>("usedSlots"),
  getAvailableSlots: () => house<number>("availableSlots"),
};

/** Checks across inventory, temporary inventory, house inventory, and bank. */
export const Items = {
  /** @returns `true` if any storage holds a stack of at least the requested quantity. */
  contains: (item: ItemAmount, quantity?: number) =>
    items<boolean>("contains", itemAmount(item, quantity)),
  /**
   * Withdraws the item from the bank if needed to meet the requested quantity.
   * @returns `true` once you hold enough in your inventory.
   */
  ensure: (item: ItemAmount, quantity?: number) => {
    const amount = itemAmount(item, quantity);
    return Effect.map(items<"held" | "missing" | "stuck">("ensure", amount), (outcome) => {
      if (outcome === "stuck") {
        console.warn(
          `${itemName(amount.query)} is in the bank, but it couldn't be withdrawn. Check that there's room for it.`,
        );
      }
      return outcome === "held";
    });
  },
};

export type QuestCadence = "none" | "daily" | "weekly" | "monthly";
export type QuestStatus = "available" | "inProgress" | "done" | "waitingForReset" | "locked";
export type ItemCount = {
  readonly itemId: number;
  readonly name: string;
  readonly quantity: number;
};
/** `choice` rewards require `rewardItemId` on turn-in, while `random` rewards grant one item from the group. */
export type QuestRewardKind = "guaranteed" | "choice" | "roll" | "random";
export type QuestReward = ItemCount & {
  readonly maxStack: number;
  readonly kind: QuestRewardKind;
  /** Drop chance as a percentage. */
  readonly dropChance: number;
};
export type Quest = {
  readonly id: number;
  readonly name: string;
  readonly status: QuestStatus;
  readonly cadence: QuestCadence;
  readonly once: boolean;
  readonly slot: number | null;
  readonly value: number | null;
  readonly requirements: readonly ItemCount[];
  readonly rewards: readonly QuestReward[];
};
export type QuestLoadOptions = {
  /** Keeps the quest log closed while loading. Defaults to `true` for `get`, `hasCompleted`, and `isOnCooldown`. */
  readonly silent?: boolean;
};
export type CompleteOptions = { readonly turnIns?: number; readonly rewardItemId?: number };
export type QuestRegistration =
  | number
  | { readonly questId: number; readonly rewardItemId?: number | null };
export type RegisteredQuest = { readonly questId: number; readonly rewardItemId: number | null };
export type QuestConfig = {
  /** Turning this off keeps existing registrations. */
  readonly enabled: boolean;
  /** Picks up rewards dropped by registered quests. */
  readonly acceptRewards: boolean;
  /** Picks up items required by registered quests. */
  readonly acceptRequirements: boolean;
};

type QuestHistory = { readonly completed: boolean; readonly onCooldown: boolean };

const questHistory = (questId: number, options: QuestLoadOptions) =>
  quests<QuestHistory | null>("history", { questId, silent: options.silent });

export const Quests = {
  get: (questId: number, options: QuestLoadOptions = {}) =>
    quests<Quest | null>("get", { questId, silent: options.silent }),
  /** @returns One boolean per quest ID, in order. */
  loadBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("loadBatch", { questIds, silent: options.silent }),
  getAccepted: () => quests<readonly Quest[]>("accepted"),
  isInProgress: (questId: number) => quests<boolean>("inProgress", { questId }),
  /** @returns `false` if the quest isn't available or hasn't been loaded with {@link Quests.get}. */
  isAvailable: (questId: number) => quests<boolean>("available", { questId }),
  canComplete: (questId: number) => quests<boolean>("canComplete", { questId }),
  /** @deprecated Since 0.6.0. Use {@link Quests.canComplete} before removal in 0.7.0. */
  getMaxTurnIns: (questId: number) => quests<number>("maxTurnIns", { questId }),
  /** @returns `true` if accepted or already in progress. */
  accept: (questId: number, options: QuestLoadOptions = {}) =>
    quests<boolean>("accept", { questId, silent: options.silent }),
  /** @returns One boolean per quest ID, in order. */
  acceptBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("acceptBatch", { questIds, silent: options.silent }),
  /**
   * Turns in the quest as many times as your items allow, or `options.turnIns` times when set.
   * Dropped item rewards may still need {@link Drops.accept}.
   *
   * @example
   * ```ts
   * import { Quests, type Quest } from "mira";
   *
   * export function* turnIn(quest: Quest, name: string) {
   *   const pick = quest.rewards.find((r) => r.kind === "choice" && r.name === name);
   *   if (!pick) return false;
   *   return yield* Quests.complete(quest.id, { rewardItemId: pick.itemId });
   * }
   * ```
   */
  complete: (questId: number, options: CompleteOptions = {}) =>
    quests<boolean>("complete", {
      questId,
      turnIns: options.turnIns,
      rewardItemId: options.rewardItemId,
    }),
  abandon: (questId: number) => quests<boolean>("abandon", { questId }),
  /** @returns `true` if the quest is marked complete, or `false` for quests without a `slot`. */
  hasCompleted: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.completed ?? false),
  /** @returns `true` if a recurring quest is waiting for its next reset. */
  isOnCooldown: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.onCooldown ?? false),
  /** Marks a slotted quest complete locally without contacting the server. */
  fakeComplete: (questId: number, options: QuestLoadOptions = {}) =>
    quests<boolean>("fakeComplete", { questId, silent: options.silent }),
  /**
   * Automatically accepts registered quests when available and turns them in when ready.
   * Quests with `choice` rewards need a `rewardItemId`; re-registering a quest updates or clears
   * that choice.
   */
  register: (quests: readonly QuestRegistration[], options?: TemporaryOptions) =>
    questRegistry<null>("register", {
      quests: quests.map(wireQuestRegistration),
      temporary: options?.temporary,
    }).pipe(Effect.asVoid),
  unregister: (questIds: readonly number[]) => questRegistry<void>("unregister", { questIds }),
  unregisterAll: () => questRegistry<void>("unregisterAll"),
  getRegistered: () => questRegistry<readonly RegisteredQuest[]>("registered"),
  getConfig: () => questRegistry<QuestConfig>("config"),
  /** Updates quest automation settings for the session, or for this run with `{ temporary: true }`. */
  configure: (changes: Partial<QuestConfig>, options?: TemporaryOptions) =>
    questRegistry<QuestConfig>("configure", {
      enabled: changes.enabled,
      acceptRewards: changes.acceptRewards,
      acceptRequirements: changes.acceptRequirements,
      temporary: options?.temporary,
    } satisfies Record<keyof QuestConfig | "temporary", unknown>),
};

// Dailies installed with Mira 0.4.0 still call Quests.load after an app update.
Object.defineProperty(Quests, "load", {
  value: (questId: number, options?: QuestLoadOptions) =>
    Effect.map(Quests.loadBatch([questId], options), ([loaded]) => loaded ?? false),
});

/** Rules for unregistered drops. */
export type DropConfig = {
  /** Turning this off keeps existing registrations. */
  readonly enabled: boolean;
  readonly acceptAc: boolean;
  readonly acceptAcMemberOnly: boolean;
  readonly acceptNonAc: boolean;
  readonly acceptNonAcMemberOnly: boolean;
  /** Rejects unregistered drops that don't match any accept rule. */
  readonly rejectOthers: boolean;
};

export const Drops = {
  getItems: () => drops<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => drops<Item | null>("item", { query: wireItemQuery(query) }),
  contains: (item: ItemAmount, quantity?: number) =>
    drops<boolean>("contains", itemAmount(item, quantity)),
  /** Picks up a drop, including hidden drops the client has already seen. */
  accept: (query: ItemQuery) => drops<boolean>("accept", { query: wireItemQuery(query) }),
  reject: (query: ItemQuery) => drops<boolean>("reject", { query: wireItemQuery(query) }),
  /** Automatically picks up the given items whenever they drop. */
  register: (items: readonly ItemQuery[], options?: TemporaryOptions) =>
    dropRegistry<null>("register", {
      items: items.map(wireItemQuery),
      temporary: options?.temporary,
    }).pipe(Effect.asVoid),
  unregister: (items: readonly ItemQuery[]) =>
    dropRegistry<void>("unregister", { items: items.map(wireItemQuery) }),
  unregisterAll: () => dropRegistry<void>("unregisterAll"),
  getRegistered: () => dropRegistry<readonly ItemQuery[]>("registered"),
  getConfig: () => dropRegistry<DropConfig>("config"),
  /** Updates drop settings for the session, or for this run with `{ temporary: true }`. */
  configure: (changes: Partial<DropConfig>, options?: TemporaryOptions) =>
    dropRegistry<DropConfig>("configure", {
      enabled: changes.enabled,
      acceptAc: changes.acceptAc,
      acceptAcMemberOnly: changes.acceptAcMemberOnly,
      acceptNonAc: changes.acceptNonAc,
      acceptNonAcMemberOnly: changes.acceptNonAcMemberOnly,
      rejectOthers: changes.rejectOthers,
      temporary: options?.temporary,
    } satisfies Record<keyof DropConfig | "temporary", unknown>),
};

/** Item query or `{ shopItemId }` to distinguish listings that share an `itemId`. */
export type ShopItemQuery = ItemQuery | { readonly shopItemId: number };
export type ShopItem = {
  readonly shopItemId: number;
  readonly itemId: number;
  readonly name: string;
  readonly description: string;
  readonly category: string;
  /** Items received per purchase. */
  readonly quantity: number;
  readonly maxStack: number;
  readonly cost: number;
  /** `true` for AC prices, `false` for gold. */
  readonly coins: boolean;
  readonly member: boolean;
  readonly level: number;
  /** Required faction reputation in total points. */
  readonly faction: { readonly id: number; readonly name: string; readonly rep: number } | null;
  /** Items consumed per merge. */
  readonly requirements: readonly ItemCount[];
};
export type Shop = {
  readonly id: number;
  readonly name: string;
  readonly merge: boolean;
  readonly limited: boolean;
  readonly house: boolean;
  readonly items: readonly ShopItem[];
};
export type QuantityOptions = { readonly quantity?: number };

const hasShopItemId = (query: ShopItemQuery): query is Exclude<ShopItemQuery, ItemQuery> =>
  typeof query !== "string" && "shopItemId" in query && typeof query.shopItemId === "number";

const wireShopItemQuery = (query: ShopItemQuery) =>
  hasShopItemId(query) ? { shopItemId: query.shopItemId } : wireItemQuery(query);

export const Shops = {
  load: (shopId: number) => shops<boolean>("load", { shopId }),
  getCurrent: () => shops<Shop | null>("current"),
  getItems: () => shops<readonly ShopItem[]>("items"),
  getItem: (query: ShopItemQuery) =>
    shops<ShopItem | null>("item", { query: wireShopItemQuery(query) }),
  isOpen: (shopId?: number) => shops<boolean>("isOpen", { shopId }),
  close: (shopId?: number) => shops<boolean>("close", { shopId }),
  canBuy: (query: ShopItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("canBuy", { query: wireShopItemQuery(query), quantity: options.quantity }),
  getMaxBuyQuantity: (query: ShopItemQuery) =>
    shops<number>("maxBuyQuantity", { query: wireShopItemQuery(query) }),
  /** Buys one item by default, or `options.quantity` items when set. */
  buy: (query: ShopItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("buy", { query: wireShopItemQuery(query), quantity: options.quantity }),
  /** Sells the entire stack unless `options.quantity` is set. */
  sell: (query: ItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("sell", { query: wireItemQuery(query), quantity: options.quantity }),
  /**
   * Applies the highest enhancement level you can buy, traveling to `/forge` or `/museum` if needed.
   * @returns `true` if enhanced or already at the highest available level.
   *
   * @example
   * ```ts
   * import { Shops } from "mira";
   *
   * export default function* () {
   *   yield* Shops.enhanceItem("Blade", { enhancement: "lucky", special: "spiral carve" });
   * }
   * ```
   */
  enhanceItem: (query: ItemQuery, selector: EnhancementSelector) =>
    shops<boolean>("enhanceItem", {
      query: wireItemQuery(query),
      enhancement: selector.enhancement,
      special: selector.special,
    }),
};

/** `"interface-only"` hides the world; `"minimal"` hides the whole game, caps it at 2 FPS, and skips cutscenes. */
export type RenderingMode = "full" | "interface-only" | "minimal";

export type GameSettings = {
  readonly infiniteRange: boolean;
  readonly provokeCell: boolean;
  readonly enemyMagnet: boolean;
  readonly skipCutscenes: boolean;
  readonly hidePlayers: boolean;
  readonly rendering: RenderingMode;
  readonly animations: boolean;
  readonly collisions: boolean;
  /** Shows or hides the death screen ad and news carousel. */
  readonly ads: boolean;
  /** Walk speed from 1 to 99 (game default is 8). */
  readonly walkSpeed: number;
  /** Frame rate from 1 to 60, or `null` before the game loads. Capped at 2 FPS in `"minimal"` rendering. */
  readonly frameRate: number | null;
  /** Local display name override, or `null` for your real name. */
  readonly customName: string | null;
  /** Local guild override, or `null` for your real guild. */
  readonly customGuild: string | null;
  /** Pauses attacks during monster counterattacks and Sun's Heat (on by default). */
  readonly antiCounter: boolean;
  /** Clears AFK status automatically. */
  readonly antiAfk: boolean;
  /**
   * Automatically walks into safe zones on supported boss maps (`ledgermayne`, `moreskulls`,
   * `ultradage`, `darkcarnax`, `astralshrine`, `queeniona`, and `magnumopus`).
   */
  readonly autoZone: boolean;
};

export type SettingsPatch = Partial<GameSettings>;

export const Settings = {
  get: () => settings<GameSettings>("get"),
  /** Updates game settings, persisting after the script ends unless `{ temporary: true }` is passed. */
  update: (patch: SettingsPatch, options?: TemporaryOptions) =>
    settings<GameSettings>("update", {
      infiniteRange: patch.infiniteRange,
      provokeCell: patch.provokeCell,
      enemyMagnet: patch.enemyMagnet,
      skipCutscenes: patch.skipCutscenes,
      hidePlayers: patch.hidePlayers,
      rendering: patch.rendering,
      animations: patch.animations,
      collisions: patch.collisions,
      ads: patch.ads,
      walkSpeed: patch.walkSpeed,
      frameRate: patch.frameRate,
      customName: patch.customName,
      customGuild: patch.customGuild,
      antiCounter: patch.antiCounter,
      antiAfk: patch.antiAfk,
      autoZone: patch.autoZone,
      temporary: options?.temporary,
    } satisfies Record<keyof SettingsPatch | "temporary", unknown>),
};

export type ExitOptions = { readonly logout?: boolean; readonly closeTab?: boolean };

export type InputCommon = { readonly label: string; readonly description?: string };
export type InputOptions = readonly [string, ...string[]];

export type Input =
  | (InputCommon & {
      readonly type: "string";
      readonly multiple?: false;
      readonly required?: boolean;
      readonly default?: string;
    })
  | (InputCommon & {
      readonly type: "string";
      readonly multiple: true;
      readonly required?: boolean;
      readonly default?: readonly string[];
    })
  | (InputCommon & {
      readonly type: "number";
      readonly integer?: boolean;
      readonly min?: number;
      readonly max?: number;
      readonly default?: number;
    })
  | (InputCommon & { readonly type: "boolean"; readonly default?: boolean })
  | (InputCommon & {
      readonly type: "select";
      readonly options: InputOptions;
      readonly multiple?: false;
      readonly default?: string;
    })
  | (InputCommon & {
      readonly type: "select";
      readonly options: InputOptions;
      readonly multiple: true;
      readonly default?: readonly string[];
    });

export type Inputs = { readonly [key: string]: Input };

export type Meta = { readonly name?: string; readonly description?: string };

export type InputValue<F> = F extends { readonly type: "number" }
  ? number
  : F extends { readonly type: "boolean" }
    ? boolean
    : F extends {
          readonly type: "select";
          readonly multiple: true;
          readonly options: readonly (infer O)[];
        }
      ? readonly O[]
      : F extends { readonly type: "select"; readonly options: readonly (infer O)[] }
        ? O
        : F extends { readonly multiple: true }
          ? readonly string[]
          : string;

export type InputValues<D extends Inputs> = { readonly [K in keyof D]: InputValue<D[K]> };

export type DialogOptions = {
  /** Dialog title; defaults to the script's name. */
  readonly title?: string;
};
export type ConfirmOptions = DialogOptions & {
  readonly confirm?: string;
  readonly cancel?: string;
};
export type PromptOptions = DialogOptions & {
  readonly default?: string;
  readonly placeholder?: string;
};

/** Overridden when a map name already includes a room number such as `"battleon-1234"`. */
export type Rooms =
  | { readonly kind: "public" }
  | {
      readonly kind: "private";
      /** Room number from 1,001 to 99,999, or `null` for a random private room. */
      readonly room: number | null;
    };

/** `"relogin"` falls back to `"restart"` if no login details are saved. */
export type WatchdogAction = "restart" | "relogin";

export type WatchdogRule = {
  /** Action to take when triggered, or `null` to disable the rule. */
  readonly action: WatchdogAction | null;
  /** Threshold in whole minutes (1–1,440). */
  readonly minutes: number;
};

/** Per-character script options from the Scripts window. */
export type ScriptOptions = {
  /** Returns home when a script starts or stops. */
  readonly safeStartStop: boolean;
  readonly restartAfterReconnect: boolean;
  readonly rooms: Rooms;
  /** Triggers after this long without kills, drops, quest activity, or map changes. */
  readonly stalled: WatchdogRule;
  readonly every: WatchdogRule;
};

/** Partial update; nested watchdog fields can also be updated individually. */
export type ScriptOptionsPatch = {
  readonly [K in keyof ScriptOptions]?: ScriptOptions[K] extends WatchdogRule
    ? Partial<WatchdogRule>
    : ScriptOptions[K];
};

const wireRooms = (rooms: Rooms) =>
  rooms.kind === "private" ? { kind: rooms.kind, room: rooms.room } : { kind: rooms.kind };

const wireWatchdogRule = (rule: Partial<WatchdogRule> | undefined) =>
  rule &&
  ({ action: rule.action, minutes: rule.minutes } satisfies Record<keyof WatchdogRule, unknown>);

export const Script = {
  options: {
    get: () => scriptOptions<ScriptOptions>("get"),
    /** Saves script options for the logged-in character. */
    update: ({ safeStartStop, restartAfterReconnect, rooms, stalled, every }: ScriptOptionsPatch) =>
      scriptOptions<ScriptOptions>("update", {
        safeStartStop,
        restartAfterReconnect,
        rooms: rooms && wireRooms(rooms),
        stalled: wireWatchdogRule(stalled),
        every: wireWatchdogRule(every),
      } satisfies Record<keyof ScriptOptionsPatch, unknown>),
  },
  alert: (message: string, { title }: DialogOptions = {}) =>
    ask<null>({ op: "alert", message, title }).pipe(Effect.asVoid),
  confirm: (message: string, { title, confirm, cancel }: ConfirmOptions = {}) =>
    ask<boolean>({ op: "confirm", message, title, confirm, cancel }),
  /** @returns The entered text (including `""` if submitted empty), or `null` if canceled. */
  prompt: (message: string, { title, default: initial, placeholder }: PromptOptions = {}) =>
    ask<string | null>({ op: "prompt", message, title, default: initial, placeholder }),
  /** Sets the live status shown in Mira and on paired dashboards, or clears it when `null`. */
  status: (message: string | null) => Effect.sync(() => publishStatus(message)),
  beep: (times = 1) =>
    script<null>(() => {
      if (!Number.isSafeInteger(times) || times < 1)
        throw new RangeError("Script.beep() expects a positive safe integer");
      return ["beep", { times: Math.min(times, 16) }];
    }).pipe(Effect.asVoid),
  /**
   * Reads the script's validated input values. Pass the exported `inputs` object to infer their
   * types.
   *
   * @example
   * ```ts
   * import { Combat, Script, type Inputs } from "mira";
   *
   * export const inputs = {
   *   monster: { type: "string", label: "Monster", required: true, default: "Frogzard" },
   * } as const satisfies Inputs;
   *
   * export default function* () {
   *   const { monster } = Script.inputs(inputs);
   *   yield* Combat.kill(monster);
   * }
   * ```
   */
  inputs: <const D extends Inputs = Inputs>(_definition?: D): InputValues<D> =>
    inputs.values as InputValues<D>,
  sleep: (duration: Duration) => Effect.sleep(duration),
  /** Aborts when the run ends, firing before cleanup on stop or {@link Script.exit}. */
  signal: stopping.signal,
  /** Stops the script from anywhere, running cleanup before any requested logout or tab close. */
  exit: ({ logout = false, closeTab = false }: ExitOptions = {}): Effect.Effect<never> =>
    Effect.withFiber((fiber) => {
      if (!stopping.signal.aborted) {
        exiting.request = { logout, closeTab };
        Deferred.doneUnsafe(exited, Effect.void);
        stopping.abort();
      }
      fiber.interruptUnsafe(fiber.id);
      return Effect.interrupt;
    }),
};

export type Subscription<A> = {
  /** Waits for the next value; fails if the subscription is closed. */
  readonly take: () => Effect.Effect<A>;
  /** Closes the subscription early; otherwise it closes when the script ends. */
  readonly close: () => Effect.Effect<void>;
};

export type Work<A, RunScope extends Scope.Scope = Scope.Scope> =
  | Effect.Effect<A, unknown, RunScope>
  | Generator<Effect.Effect<unknown, unknown, RunScope>, A, never>;

export type Listener = {
  /** Stops listening, interrupting any running handler and waiting for its cleanup. */
  readonly stop: () => Effect.Effect<void>;
};

export type Handler<A> = (value: A, listener: Listener) => Work<unknown>;

export type ClientPacket = {
  readonly from: "client";
  readonly cmd: string;
  /** Packet arguments after the room ID. */
  readonly args: readonly string[];
};
export type ServerPacket =
  | {
      readonly from: "server";
      readonly format: "json";
      readonly cmd: string;
      readonly data: Readonly<Record<string, unknown>>;
    }
  | {
      readonly from: "server";
      readonly format: "str";
      readonly cmd: string;
      /** Packet arguments after the room ID. */
      readonly args: readonly string[];
    };
export type Packet = ClientPacket | ServerPacket;

/** Matches packets against any specified fields. */
export type PacketFilter = {
  readonly from?: "client" | "server";
  readonly cmd?: string | readonly string[];
};
export type PacketFor<F extends PacketFilter> = F extends { readonly from: "client" }
  ? ClientPacket
  : F extends { readonly from: "server" }
    ? ServerPacket
    : Packet;

const CLOSED = "the subscription is closed";

const lost: unique symbol = Symbol("lost");
type Lost = typeof lost;
type Batch<I> = {
  readonly items: readonly (I | { readonly lost: true })[];
  readonly lagged: boolean;
};
type Read<I, A> = (item: I) => A | undefined;

let lastFeed = 0;

const openFeed = <I extends object, A>(
  subscribe: (id: number) => Effect.Effect<unknown>,
  read: Read<I, A>,
): Effect.Effect<Subscription<A | Lost>, never, Scope.Scope> =>
  Effect.gen(function* () {
    const parent = yield* Effect.scope;
    const id = ++lastFeed;
    let pulling: Deferred.Deferred<void> | undefined;
    const release = Effect.suspend(() => {
      if (pulling !== undefined) Deferred.doneUnsafe(pulling, Effect.void);
      return feeds<void>("close", { id });
    });
    const scope = yield* Effect.uninterruptibleMask((restore) =>
      Effect.gen(function* () {
        // The feed may already be open when we cancel. Ending the run drops all its feeds.
        yield* Effect.onInterrupt(restore(subscribe(id)), () =>
          stopping.signal.aborted ? Effect.void : release,
        );
        const scope = yield* Scope.fork(parent);
        yield* Scope.addFinalizer(scope, release);
        return scope;
      }),
    );
    const closed = () => scope.state._tag === "Closed";
    const buffer: (A | Lost)[] = [];
    const pull = feeds<Batch<I>>("next", { id }).pipe(
      Effect.map(({ items, lagged }) => {
        if (lagged) console.warn("A subscription fell behind and dropped what it was holding.");
        for (const item of items) {
          const value = "lost" in item ? lost : read(item as I);
          if (value !== undefined) buffer.push(value);
        }
      }),
      Effect.ensuring(
        Effect.sync(() => {
          pulling = undefined;
        }),
      ),
    );
    const pulled = (done: Deferred.Deferred<void>) =>
      Effect.catchCause(Deferred.await(done), (cause) =>
        closed() ? Effect.void : Effect.failCause(cause),
      );
    const waitForPull = Effect.uninterruptibleMask((restore) => {
      if (closed() || buffer.length > 0) return Effect.void;
      if (pulling !== undefined) return restore(pulled(pulling));
      const done = Deferred.makeUnsafe<void>();
      pulling = done;
      return Effect.andThen(
        Effect.forkIn(pull.pipe(Deferred.into(done)), scope),
        restore(pulled(done)),
      );
    });
    const take: Effect.Effect<A | Lost> = Effect.suspend(() => {
      if (closed()) return Effect.die(new Error(CLOSED));
      if (buffer.length > 0) return Effect.succeed(buffer.shift() as A | Lost);
      return Effect.andThen(waitForPull, take);
    });
    const close = Scope.close(scope, Exit.void);
    return { take: () => take, close: () => close };
  });

const skipLost = <A>({ take, close }: Subscription<A | Lost>): Subscription<A> => ({
  take: () =>
    Effect.gen(function* () {
      while (true) {
        const value = yield* take();
        if (value !== lost) return value;
      }
    }),
  close,
});

const run = <A, RunScope extends Scope.Scope>(work: Work<A, RunScope>): Yielded<A, RunScope> =>
  Effect.isEffect(work) ? work : drive(work);

export type Body<A, RunScope extends Scope.Scope = Scope.Scope> = () => Work<A, RunScope>;

const perform = <A, RunScope extends Scope.Scope>(
  body: Body<A, RunScope>,
): Effect.Effect<A, never, RunScope> => Effect.orDie(Effect.suspend(() => run(body())));

const failingTheScript = <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.onExit(effect, (exit) =>
    Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)
      ? Deferred.failCause(failed, exit.cause)
      : Effect.void,
  );

const listen = <A>(
  subscribe: Effect.Effect<Subscription<A>, never, Scope.Scope>,
  handler: Handler<A>,
): Effect.Effect<Listener> =>
  Effect.gen(function* () {
    yield* requireBackground;
    const { take, close } = yield* subscribe;
    const listener: Listener = {
      stop: () =>
        Effect.withFiber((current) =>
          Effect.ensuring(current === fiber ? Effect.interrupt : Fiber.interrupt(fiber), close()),
        ),
    };
    const loop = Effect.forever(
      Effect.flatMap(take(), (value) =>
        Effect.scoped(Effect.suspend(() => run(handler(value, listener)))),
      ),
    );
    const fiber = yield* Effect.forkScoped(failingTheScript(loop));
    return listener;
  }).pipe(Scope.provide(background));

export type ForOptions = {
  /** Maximum wait time after `trigger` finishes; waits indefinitely when omitted. */
  readonly timeout?: Duration;
  /** Action to run once Mira starts listening; returning `false` cancels the wait. */
  readonly trigger?: Body<boolean>;
};

const waitFor = <A>(
  open: Effect.Effect<Subscription<A | Lost>, never, Scope.Scope>,
  { timeout, trigger }: ForOptions,
): Effect.Effect<A | null> =>
  Effect.scoped(
    Effect.gen(function* () {
      const { take } = yield* open;
      if (trigger !== undefined && !(yield* perform(trigger))) return null;
      const first = Effect.map(take(), (value) => (value === lost ? null : value));
      return timeout === undefined
        ? yield* first
        : Option.getOrNull(yield* Effect.timeoutOption(first, timeout));
    }),
  );

type RawPacket = { readonly from: "client" | "server"; readonly packet: string };

const readPacket =
  (cmds: readonly string[] | undefined): Read<RawPacket, Packet> =>
  ({ from, packet }) => {
    const read = from === "client" ? readClient(packet) : readServer(packet);
    return read !== undefined && (cmds === undefined || cmds.includes(read.cmd)) ? read : undefined;
  };

const readClient = (packet: string): ClientPacket | undefined => {
  const start = packet.indexOf("%xt%");
  if (start < 0) return undefined;
  const parts = packet.slice(start + 1, packet.lastIndexOf("%")).split("%");
  const cmd = parts[2];
  return cmd === undefined ? undefined : { from: "client", cmd, args: parts.slice(4) };
};

const readServer = (packet: string): ServerPacket | undefined => {
  let parsed: unknown;
  try {
    parsed = JSON.parse(packet);
  } catch {
    return undefined;
  }
  if (typeof parsed !== "object" || parsed === null) return undefined;
  const { type, dataObj } = parsed as { readonly type?: unknown; readonly dataObj?: unknown };
  if (
    type === "json" &&
    typeof dataObj === "object" &&
    dataObj !== null &&
    !Array.isArray(dataObj)
  ) {
    const data = dataObj as Readonly<Record<string, unknown>>;
    return typeof data["cmd"] === "string"
      ? { from: "server", format: "json", cmd: data["cmd"], data }
      : undefined;
  }
  if (type === "str" && Array.isArray(dataObj) && typeof dataObj[0] === "string") {
    return { from: "server", format: "str", cmd: dataObj[0], args: dataObj.slice(2).map(String) };
  }
  return undefined;
};

const openPackets = <F extends PacketFilter>(filter: F) => {
  const cmds = typeof filter.cmd === "string" ? [filter.cmd] : filter.cmd;
  return openFeed(
    (id) => packets("subscribe", { id, from: filter.from, cmds }),
    readPacket(cmds) as Read<RawPacket, PacketFor<F>>,
  );
};

export const Packets = {
  /** Streams matching packets. For a single reply, use {@link Wait.forPacket}. */
  subscribe: <const F extends PacketFilter>(
    filter: F = {} as F,
  ): Effect.Effect<Subscription<PacketFor<F>>, never, Scope.Scope> =>
    Effect.map(openPackets(filter), skipLost),
  /**
   * @example
   * ```ts
   * import { Packets, Script } from "mira";
   *
   * export default function* () {
   *   const filter = { from: "server", cmd: ["dropItem", "getDrop"] } as const;
   *   const drops = yield* Packets.on(filter, function* (packet) {
   *     if (packet.format === "json") console.log(packet.cmd, packet.data);
   *   });
   *   yield* Script.sleep("1 minute");
   *   yield* drops.stop();
   * }
   * ```
   */
  on: <const F extends PacketFilter>(
    filter: F,
    handler: Handler<PacketFor<F>>,
  ): Effect.Effect<Listener> => listen(Packets.subscribe(filter), handler),
  /** Sends a raw `%xt%zm%cmd%room%...%` packet to the server. */
  sendToServer: (packet: `%xt%zm%${string}%`) => packets<boolean>("sendToServer", { packet }),
  /** Injects a JSON packet into the client as if it came from the server. */
  sendToClient: (data: { readonly cmd: string; readonly [key: string]: unknown }) =>
    packets<boolean>(() => ["sendToClient", { data: snapshotJsonObject(data) }]),
};

/** @group Events */
export type GameEvent =
  | { readonly type: "monsterDeath"; readonly monMapId: number }
  /** An item dropped and is waiting to be accepted or rejected. */
  | {
      readonly type: "itemDrop";
      readonly itemId: number;
      readonly name: string;
      readonly quantity: number;
    }
  | {
      readonly type: "afk";
      readonly username: string;
      readonly self: boolean;
      readonly afk: boolean;
    }
  /** Zone change; `""` is the map's default zone. */
  | { readonly type: "zone"; readonly zone: string }
  | { readonly type: "mapJoined"; readonly map: string }
  | {
      readonly type: "cellChanged";
      readonly username: string;
      readonly self: boolean;
      readonly cell: string;
      readonly pad: string;
    }
  | { readonly type: "playerJoined"; readonly username: string; readonly self: boolean }
  | { readonly type: "playerLeft"; readonly username: string; readonly self: boolean }
  | { readonly type: "logout" }
  /** `"idle"` covers both respawning and leaving combat. */
  | {
      readonly type: "playerState";
      readonly username: string;
      readonly self: boolean;
      readonly state: State;
    }
  | { readonly type: "monsterRespawn"; readonly monMapId: number }
  | { readonly type: "counterAttackStart"; readonly monMapId: number }
  | { readonly type: "counterAttackStop"; readonly monMapId: number }
  | {
      readonly type: "auraAdded";
      readonly name: string;
      readonly targetType: "monster" | "player";
      /** Monster `monMapId` or player `userId`. */
      readonly targetId: number;
      readonly self: boolean;
      /** Duration in seconds. */
      readonly duration: number | null;
      readonly icon: string | null;
    }
  | {
      readonly type: "auraRemoved";
      readonly name: string;
      readonly targetType: "monster" | "player";
      /** Monster `monMapId` or player `userId`. */
      readonly targetId: number;
      readonly self: boolean;
    }
  /** Combat or server message; `monMapId` is set when a monster speaks. */
  | { readonly type: "message"; readonly text: string; readonly monMapId: number | null }
  /** An item went directly into your inventory or temporary inventory. */
  | {
      readonly type: "itemAdded";
      readonly itemId: number;
      readonly name: string;
      readonly quantity: number;
      readonly temp: boolean;
    }
  | { readonly type: "questCompleted"; readonly questId: number; readonly name: string };
/** @group Events */
export type EventType = GameEvent["type"];
/** @group Events */
export type EventOf<T extends EventType> = Extract<GameEvent, { readonly type: T }>;
/**
 * Matches events whose fields equal every specified value.
 *
 * @group Events
 */
export type EventFilter<T extends EventType> = { readonly type: T } & Partial<
  Omit<EventOf<T>, "type">
>;

const eventFields: {
  readonly [T in EventType]: Readonly<Record<keyof Omit<EventOf<T>, "type">, true>>;
} = {
  monsterDeath: { monMapId: true },
  itemDrop: { itemId: true, name: true, quantity: true },
  afk: { username: true, self: true, afk: true },
  zone: { zone: true },
  mapJoined: { map: true },
  cellChanged: { username: true, self: true, cell: true, pad: true },
  playerJoined: { username: true, self: true },
  playerLeft: { username: true, self: true },
  logout: {},
  playerState: { username: true, self: true, state: true },
  monsterRespawn: { monMapId: true },
  counterAttackStart: { monMapId: true },
  counterAttackStop: { monMapId: true },
  auraAdded: {
    name: true,
    targetType: true,
    targetId: true,
    self: true,
    duration: true,
    icon: true,
  },
  auraRemoved: { name: true, targetType: true, targetId: true, self: true },
  message: { text: true, monMapId: true },
  itemAdded: { itemId: true, name: true, quantity: true, temp: true },
  questCompleted: { questId: true, name: true },
};

const wireEventFilter = (filter: {
  type: EventType;
  [key: string]: string | number | boolean | null | undefined;
}): WireArgs["events"][1]["filter"] => {
  const { type } = filter;
  const encoded = [];
  for (const key of Object.keys(eventFields[type] ?? {})) {
    const value = filter[key];
    if (value !== undefined)
      encoded.push([key, typeof value === "number" ? { number: String(value) } : value] as const);
  }
  return { type, fields: encoded };
};

const openEvents = <T extends EventType>(filter: EventFilter<T>) =>
  openFeed<EventOf<T>, EventOf<T>>(
    (id) => events("subscribe", { id, filter: wireEventFilter(filter) }),
    (event) => event,
  );

export const Events = {
  /**
   * Streams matching events. For a single event, use {@link Wait.forEvent}.
   *
   * @example
   * ```ts
   * import { Events } from "mira";
   *
   * export default function* () {
   *   const messages = yield* Events.subscribe({ type: "message" });
   *   for (let i = 0; i < 3; i++) {
   *     const message = yield* messages.take();
   *     console.log(message.text);
   *   }
   * }
   * ```
   */
  subscribe: <const T extends EventType>(
    filter: EventFilter<T>,
  ): Effect.Effect<Subscription<EventOf<T>>, never, Scope.Scope> =>
    Effect.map(openEvents(filter), skipLost),
  /**
   * Handles matching events sequentially in the background; uncaught errors stop the script.
   *
   * @example
   * ```ts
   * import { Events, Script } from "mira";
   *
   * export default function* () {
   *   const death = { type: "playerState", self: true, state: "dead" } as const;
   *   const alert = yield* Events.on(death, () => Script.beep(2));
   *   yield* Script.sleep("10 minutes");
   *   yield* alert.stop();
   * }
   * ```
   */
  on: <const T extends EventType>(
    filter: EventFilter<T>,
    handler: Handler<EventOf<T>>,
  ): Effect.Effect<Listener> => listen(Events.subscribe(filter), handler),
};

export type UntilOptions = {
  /**
   * Delay between checks.
   * @defaultValue 100 millis
   */
  readonly interval?: Duration;
  /** Maximum wait time; waits indefinitely when omitted. */
  readonly timeout?: Duration;
};

const poll = <RunScope extends Scope.Scope>(
  condition: Body<boolean, RunScope>,
  interval: Duration,
) =>
  Effect.gen(function* () {
    while (!(yield* perform(condition))) yield* Effect.sleep(interval);
    return true;
  });

export const Wait = {
  /**
   * Polls `condition` immediately and at `interval` until it returns `true`.
   * @returns `true` once the condition holds, or `false` on timeout.
   *
   * @example
   * ```ts
   * import { Player, Wait } from "mira";
   *
   * export default function* () {
   *   const ready = yield* Wait.until(Player.isReady, { timeout: "30 seconds" });
   *   if (ready) yield* Player.joinMap("battleon");
   * }
   * ```
   */
  until: <RunScope extends Scope.Scope = never>(
    condition: Body<boolean, RunScope>,
    { interval = "100 millis", timeout }: UntilOptions = {},
  ): Effect.Effect<boolean, never, RunScope> =>
    timeout === undefined
      ? poll(condition, interval)
      : poll(condition, interval).pipe(Effect.timeoutOption(timeout), Effect.map(Option.isSome)),
  /**
   * Waits for the next packet matching `filter`.
   * @returns The matching packet, or `null` on timeout, disconnect, or if `trigger` returns `false`.
   *
   * @example
   * ```ts
   * import { Quests, Wait } from "mira";
   *
   * export default function* () {
   *   const weeklySpin = 3076;
   *   if (!(yield* Quests.canComplete(weeklySpin))) return;
   *   const spin = yield* Wait.forPacket(
   *     { from: "server", cmd: "Wheel" },
   *     { trigger: () => Quests.complete(weeklySpin), timeout: "5 seconds" },
   *   );
   *   if (spin?.format === "json") console.log(spin.data);
   * }
   * ```
   */
  forPacket: <const F extends PacketFilter>(
    filter: F,
    options: ForOptions = {},
  ): Effect.Effect<PacketFor<F> | null> => waitFor(openPackets(filter), options),
  /**
   * Waits for the next event matching `filter`.
   * @returns The matching event (including `logout` on disconnect), or `null` on timeout, disconnect, or if `trigger` returns `false`.
   *
   * @example
   * ```ts
   * import { Drops, Quests, Wait } from "mira";
   *
   * export default function* () {
   *   const eldersBlood = { itemId: 5586 };
   *   const drop = yield* Wait.forEvent(
   *     { type: "itemDrop", ...eldersBlood },
   *     { trigger: () => Quests.complete(802), timeout: "5 seconds" },
   *   );
   *   if (drop) yield* Drops.accept(eldersBlood);
   * }
   * ```
   */
  forEvent: <const T extends EventType>(
    filter: EventFilter<T>,
    options: ForOptions = {},
  ): Effect.Effect<EventOf<T> | null> => waitFor(openEvents(filter), options),
};

export type SessionPlace = {
  readonly server: string;
  readonly map: string;
  readonly room: number | null;
  /** House owner's username when in a house; use {@link Player.goToPlayer} to visit. */
  readonly house: string | null;
  readonly cell: string;
  readonly pad: string;
};

export type SessionStatus = {
  readonly username: string;
  /** `true` for the tab running this script. */
  readonly self: boolean;
  /** Current location, or `null` while offline or outside a map. */
  readonly place: SessionPlace | null;
  readonly script: string | null;
};

type Watched = { readonly version: number; readonly status: SessionStatus | null };

const watchSession = (username: string): Effect.Effect<SessionStatus | null> => {
  let after: number | null = null;
  return Effect.suspend(() =>
    Effect.map(session<Watched>("watch", { username, after }), ({ version, status }) => {
      after = version;
      return status;
    }),
  );
};

const subscribeSession = (username: string): Subscription<SessionStatus | null> => {
  const changed = watchSession(username);
  const closed = Deferred.makeUnsafe<never>();
  const take = Effect.suspend(() =>
    Deferred.isDoneUnsafe(closed)
      ? Deferred.await(closed)
      : Effect.raceFirst(changed, Deferred.await(closed)),
  );
  return {
    take: () => take,
    close: () => Effect.asVoid(Deferred.die(closed, new Error(CLOSED))),
  };
};

export const Session = {
  /** Lists every open tab, including the current one. */
  getAll: () => session<readonly SessionStatus[]>("all"),
  get: (username: string) => session<SessionStatus | null>("get", { username }),
  /**
   * Watches a character's tab status. The first `take()` yields the current status, and later
   * calls yield the latest state (`null` when no tab is open for that character).
   *
   * @example
   * ```ts
   * import { Session } from "mira";
   *
   * export default function* () {
   *   const leader = yield* Session.subscribe("Leader");
   *   while (true) {
   *     const status = yield* leader.take();
   *     if (!status) return;
   *     console.log(status.place?.map ?? "Outside a map");
   *   }
   * }
   * ```
   */
  subscribe: (username: string): Effect.Effect<Subscription<SessionStatus | null>> =>
    Effect.sync(() => subscribeSession(username)),
  /** Calls `handler` with the character's current status and again whenever it changes. */
  on: (username: string, handler: Handler<SessionStatus | null>): Effect.Effect<Listener> =>
    listen(
      Effect.sync(() => {
        const take = watchSession(username);
        return { take: () => take, close: () => Effect.void };
      }),
      handler,
    ),
};

/**
 * Direct access to Flash game state, starting from the game root object. Display objects and
 * circular references cannot be serialized and throw.
 *
 * @example
 * ```ts
 * import { Flash } from "mira";
 *
 * export default function* () {
 *   const path = "world.monsters.0.objData.strMonName";
 *   if (!(yield* Flash.isNull(path))) console.log(yield* Flash.get<string>(path));
 * }
 * ```
 */
export const Flash = {
  /**
   * Missing intermediate segments, undeclared class members, and invalid Vector indices throw
   * (check with {@link Flash.isNull} first if a path may not exist).
   * @returns The value at `path`, or `null` for a missing final key on a dynamic object or array.
   */
  get: <A = Json>(path: string) => flash<A | null>("get", { path }),
  getStatic: <A = Json>(path: string) => flash<A | null>("getStatic", { path }),
  /** @returns `true` if any segment along `path` is null or missing. */
  isNull: (path: string) => flash<boolean>("isNull", { path }),
  set: (path: string, value: Json) => flash<void>("set", { path, value }),
  call: <A = Json>(path: string, ...args: readonly Json[]) =>
    flash<A | null>("call", { path, args }),
};

export type Json =
  | null
  | boolean
  | number
  | string
  | readonly Json[]
  | { readonly [key: string]: Json };

export type ArmyInfo = {
  readonly name: string;
  /** 1-based player number in config order. */
  readonly number: number;
  readonly size: number;
  readonly room: number;
  readonly players: readonly string[];
};

export type ArmyStepOptions = {
  /** Ends the army if exceeded; waits indefinitely when omitted. */
  readonly timeout?: Duration | undefined;
};

export type ArmyUntilOptions = ArmyStepOptions & {
  /**
   * Minimum time between rounds.
   * @defaultValue 500 millis
   */
  readonly interval?: Duration;
};

export type ArmyMapOptions = CellOptions & ArmyStepOptions;

export type ArmyUntil<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly done: Body<boolean, RunScope>;
  readonly work: Body<unknown, RunScope>;
};

export type ArmyTurns<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly players: readonly number[];
  /** Called on your turn; return `true` when you act, or `false` / `void` to pass. */
  readonly turn: Body<boolean | void, RunScope>;
};

export type Rotation = { readonly stop: () => Effect.Effect<void> };

export type LoopTauntTarget<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly target: MonsterQuery;
  /** Player numbers in turn order. */
  readonly players: readonly number[];
  /** `"focus"` to renew Focus as it wears off, or `{ includes }` to match a combat or server message. */
  readonly on: "focus" | { readonly includes: string };
  /** Skips your turn when this returns `true`. */
  readonly skipWhen?: Body<boolean, RunScope>;
};

/**
 * Priority-ordered groups of taunt targets; the army taunts the first group that still has living
 * targets. Each monster can appear once per plan and each player once per group.
 */
export type LoopTauntPlan<RunScope extends Scope.Scope = Scope.Scope> =
  readonly (readonly LoopTauntTarget<RunScope>[])[];

// Repeating safePot works around a consumable slot bug when changing classes.
const GEAR = [
  "safeClass",
  "safePot",
  "class",
  "safePot",
  "weapon",
  "cape",
  "helm",
  "armor",
  "pet",
] as const;

type Gear = { readonly [Field in (typeof GEAR)[number] | "scroll"]: string | null } & {
  readonly pots: readonly string[] | null;
};

let joined: ArmyInfo | undefined;

const armyTimeoutMs = (timeout: Duration | undefined) =>
  timeout === Infinity ? undefined : millis("timeout", timeout);

function start(name: string): Effect.Effect<ArmyInfo>;
function start(
  name: string,
  options: { readonly timeout: Duration },
): Effect.Effect<ArmyInfo | null>;
function start(
  name: string,
  { timeout }: { readonly timeout?: Duration } = {},
): Effect.Effect<ArmyInfo | null> {
  return army<ArmyInfo | null>(() => ["start", { name, timeoutMs: armyTimeoutMs(timeout) }]).pipe(
    Effect.map((info) => {
      if (info !== null) joined = info;
      return info;
    }),
  );
}

const sync = (label: string, { timeout }: ArmyStepOptions = {}): Effect.Effect<void> =>
  Effect.asVoid(army<null>(() => ["sync", { label, timeoutMs: armyTimeoutMs(timeout) }]));

const gather = <A extends Json>(
  label: string,
  value: A,
  { timeout }: ArmyStepOptions = {},
): Effect.Effect<readonly A[]> =>
  army<readonly A[]>(() => ["gather", { label, value, timeoutMs: armyTimeoutMs(timeout) }]);

const until = <RunScope extends Scope.Scope = never>(
  label: string,
  { done, work }: ArmyUntil<RunScope>,
  { interval = "500 millis", timeout }: ArmyUntilOptions = {},
): Effect.Effect<void, never, RunScope> =>
  Effect.gen(function* () {
    const timeoutMs = armyTimeoutMs(timeout);
    let last = yield* perform(done);
    if (yield* army<boolean>("until", { label, done: last })) return;
    const round = Effect.gen(function* () {
      yield* Effect.all([perform(work), Effect.sleep(interval)], { concurrency: 2 });
      const now = yield* perform(done);
      if (now === last) return;
      last = now;
      yield* army<boolean>("report", { done: now });
    });
    yield* Effect.raceFirst(army<null>("settle", { timeoutMs }), Effect.forever(round));
  });

const joinMap = (map: string, options: ArmyMapOptions = {}): Effect.Effect<boolean> =>
  Effect.gen(function* () {
    const { timeout } = options;
    const [base = ""] = map.split("-", 1);
    const name = base.trim();
    const label = name ? `joinMap ${name}` : "joinMap";
    yield* sync(label, { timeout });
    const room = joined?.room;
    const arrived =
      name !== "" &&
      room !== undefined &&
      (yield* Player.joinMap(`${name}-${room}`, options)) &&
      (yield* World.getRoomNumber()) === room;
    return (yield* gather(label, arrived, { timeout })).every(Boolean);
  });

const drink = (pot: string): Effect.Effect<boolean> =>
  Effect.gen(function* () {
    const item = yield* Inventory.getItem(pot);
    if (item === null) return false;
    if (["elixir", "tonic"].includes(item.link.trim().toLowerCase())) {
      return yield* Inventory.use(pot);
    }
    if (!(yield* Inventory.equip(pot))) return false;
    if (!(yield* Combat.useSkill(5, { force: true, waitUntilReady: true }))) return false;
    return yield* Wait.until(
      () => Effect.map(Inventory.getQuantity(pot), (left) => left < item.quantity),
      { timeout: "5 seconds" },
    );
  });

const equipSet = (name: string, { timeout }: ArmyStepOptions = {}): Effect.Effect<boolean> =>
  Effect.gen(function* () {
    const timeoutMs = armyTimeoutMs(timeout);
    const gear = yield* army<Gear>("gear", { name });
    let equipped = true;
    for (const field of GEAR) {
      const item = gear[field];
      if (item !== null) equipped = (yield* Inventory.equip(item)) && equipped;
    }
    for (const pot of gear.pots ?? []) equipped = (yield* drink(pot)) && equipped;
    if (gear.scroll !== null) equipped = (yield* Inventory.equip(gear.scroll)) && equipped;
    const results = yield* army<readonly boolean[]>("gather", {
      label: `equipSet ${name}`,
      value: equipped,
      timeoutMs,
    });
    return results.every(Boolean);
  });

const requireBackground = Effect.suspend(() =>
  stopping.signal.aborted || background.state._tag === "Closed"
    ? Effect.die(new Error("Cannot start background work during script cleanup."))
    : Effect.void,
);

const inBackground = <E, R>(work: Effect.Effect<void, E, R>) =>
  Effect.map(
    Effect.forkIn(failingTheScript(work), background, { startImmediately: true }),
    (fiber) => ({ stop: () => Fiber.interrupt(fiber) }),
  );

const takeTurns = <RunScope extends Scope.Scope = never>(
  label: string,
  { players, turn }: ArmyTurns<RunScope>,
): Effect.Effect<Rotation, never, RunScope> =>
  Effect.gen(function* () {
    yield* requireBackground;
    if (!(yield* army<boolean>("rotate", { label, players }))) return { stop: () => Effect.void };
    const taking = Effect.gen(function* () {
      let acted: boolean | null = null;
      while (true) {
        yield* army<null>("turn", { label, acted });
        acted = (yield* run(turn())) ?? false;
      }
    });
    return yield* inBackground(Effect.ensuring(taking, army<null>("leave", { label })));
  });

type TauntTurn = { readonly lease: number; readonly assignment: number };

export type Following = { readonly stop: () => Effect.Effect<void> };

type Unreachable =
  | { readonly reason: "notFound" | "lockedZone" | "roomFull" | "ignoringGoto" | "room" | "cell" }
  | { readonly reason: "server"; readonly server: string; readonly message: string };

const unreachable = (leader: string, why: Unreachable): string => {
  switch (why.reason) {
    case "notFound":
      return `Can't find ${leader} on this server. Still trying.`;
    case "lockedZone":
      return `${leader} is in a locked zone. Still trying.`;
    case "roomFull":
      return `${leader}'s room is full. Still trying.`;
    case "ignoringGoto":
      return `${leader} is ignoring goto requests. Still trying.`;
    case "server":
      return `Couldn't switch to ${why.server}: ${why.message.replace(/\.$/, "")}. Still trying.`;
    case "room":
      return `Couldn't join ${leader}'s room. Still trying.`;
    case "cell":
      return `Couldn't reach ${leader}'s cell. Still trying.`;
  }
};

const followPlayer = (username: string): Effect.Effect<Following> =>
  Effect.gen(function* () {
    yield* requireBackground;
    yield* follow<null>("start", { username });
    const leader = username.trim();
    let stopped = false;
    const following = Effect.gen(function* () {
      while (true) {
        const why = yield* follow<Unreachable | null>("next");
        if (stopped || why === null) return;
        console.warn(unreachable(leader, why));
      }
    });
    return yield* inBackground(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(following, { startImmediately: true });
        // Cancelling next mid-switch can strand the tab between logout and login.
        yield* Effect.onInterrupt(Fiber.join(fiber), () => {
          stopped = true;
          return Effect.andThen(follow<null>("stop"), Fiber.join(fiber));
        });
      }),
    );
  });

const loopTaunt = <RunScope extends Scope.Scope = never>(
  plan: LoopTauntPlan<RunScope>,
  { timeout }: ArmyStepOptions = {},
): Effect.Effect<Rotation, never, RunScope> =>
  Effect.gen(function* () {
    yield* requireBackground;
    const targets = plan.flat();
    yield* army<null>("loopTaunt", {
      plan: plan.map((group) =>
        group.map(({ target, players, on, skipWhen }) => ({
          target: wireMonsterQuery(target),
          players,
          on: on === "focus" ? { type: "focus" } : { type: "message", includes: on.includes },
          skips: skipWhen !== undefined,
        })),
      ),
      timeoutMs: armyTimeoutMs(timeout),
    });
    const taunting = Effect.gen(function* () {
      let answered: { readonly lease: number; readonly cast: boolean } | null = null;
      while (true) {
        const turn: TauntTurn | null = yield* army<TauntTurn | null>("tauntTurn", { answered });
        if (turn === null) return;
        const skipWhen: Body<boolean, RunScope> | undefined = targets[turn.assignment]?.skipWhen;
        const skip: boolean =
          skipWhen !== undefined &&
          Option.getOrElse(
            yield* failingTheScript(run(skipWhen())).pipe(Effect.timeoutOption("1 second")),
            () => true,
          );
        answered = { lease: turn.lease, cast: !skip };
      }
    });
    return yield* inBackground(Effect.ensuring(taunting, army<null>("tauntLeave")));
  });

/** Coordinates multiple accounts running the same script; every member must reach shared steps in the same order. */
export const Army = {
  /**
   * Joins the army defined in `~/Mira/armies/<name>.yaml` and waits for all players.
   * @returns Army info, or `null` if `timeout` elapses first.
   */
  start,
  /** Waits until every player reaches the same `label`. */
  sync,
  /**
   * Waits for every player at `label` and exchanges a value from each.
   * @returns Everyone's values in config order.
   */
  gather,
  /**
   * Runs `work` repeatedly until `done` returns `true` for every player.
   *
   * @example
   * ```ts
   * import { Army, Combat, Quests } from "mira";
   *
   * export default function* () {
   *   yield* Army.start("example");
   *   if (!(yield* Army.joinMap("arcangrove", { cell: "LeftBack" }))) return;
   *   const accepted = yield* Army.gather("quest", yield* Quests.accept(802));
   *   if (!accepted.every(Boolean)) return;
   *   yield* Army.until("ready to turn in", {
   *     done: () => Quests.canComplete(802),
   *     work: () => Combat.kill("Gorillaphant"),
   *   });
   * }
   * ```
   */
  until,
  /**
   * Moves the army into the configured room of `map`.
   * @returns `true` only if every player arrives.
   */
  joinMap,
  /**
   * Equips the named gear set from the army config (swapping through `safeClass`/`safePot` before
   * `class` and gear, consuming `pots` in order, and equipping `scroll` last).
   * @returns `true` only if every player equips their set.
   */
  equipSet,
  /** Runs a background turn rotation across the listed players in order. */
  takeTurns,
  /**
   * Runs a Scroll of Enrage taunt rotation in the background until stopped or you leave the map.
   * Every army member must see the same targets and pass the same plan.
   *
   * @example
   * ```ts
   * import { Army, Combat } from "mira";
   *
   * export default function* () {
   *   yield* Army.start("example");
   *   const target = { monMapId: 1 };
   *   const rotation = yield* Army.loopTaunt([[{ target, players: [1, 2], on: "focus" }]]);
   *   yield* Combat.kill(target);
   *   yield* rotation.stop();
   * }
   * ```
   */
  loopTaunt,
};
