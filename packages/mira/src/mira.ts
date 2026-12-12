/** @module mira */
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Durations from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Scope from "effect/Scope";

import { drive } from "./drive.ts";
import { inputs } from "./inputs.ts";
import { exited, exiting, failed, stopping } from "./run.ts";
import { ask, call } from "./call.ts";

export type { AbortEvent, AbortListener, AbortSignal } from "./abort.ts";

declare const console: { readonly warn: (message: string) => void };

const army = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "army", op, ...args });

const auth = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "auth", op, ...args });

const autoRelogin = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "autoRelogin", op, ...args });

const scriptOptions = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "scriptOptions", op, ...args });

const player = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "player", op, ...args });

const players = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "players", op, ...args });

const world = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "world", op, ...args });

const combat = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "combat", op, ...args });

const inventory = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "inventory", op, ...args });

const tempInventory = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "tempInventory", op, ...args });

const bank = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "bank", op, ...args });

const house = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "house", op, ...args });

const items = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "items", op, ...args });

const quests = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "quests", op, ...args });

const drops = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "drops", op, ...args });

const questRegistry = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "questRegistry", op, ...args });

const dropRegistry = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "dropRegistry", op, ...args });

const boostRegistry = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "boostRegistry", op, ...args });

const shops = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "shops", op, ...args });

const packets = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "packets", op, ...args });

const events = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "events", op, ...args });

const settings = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "settings", op, ...args });

const feeds = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "feeds", op, ...args });

const session = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "session", op, ...args });

const follow = <A>(op: string, args: object = {}): Effect.Effect<A> =>
  call<A>({ domain: "follow", op, ...args });

const flash = <A>(op: string, args: object): Effect.Effect<A> =>
  call<A>({ domain: "flash", op, ...args });

const millis = (duration: Duration | undefined): number | undefined =>
  duration === undefined ? undefined : Math.ceil(Durations.toMillis(duration));

const wireStep = <S extends PriorityStep>(step: S) => ({
  ...step,
  pauseAfter: millis(step.pauseAfter),
});

const wireProfile = (profile: Profile) => ({
  ...profile,
  priority: profile.priority?.map(wireStep),
  steps: profile.steps.map(wireStep),
});

const wireQuestRegistration = (quest: QuestRegistration) =>
  typeof quest === "number" ? { questId: quest } : quest;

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

/** Manage your login and server connection. */
export const Auth = {
  isLoggedIn: () => auth<boolean>("loggedIn"),
  getUsername: () => auth<string | null>("username"),
  getServer: () => auth<string | null>("server"),
  getServers: () => auth<readonly Server[]>("servers"),
  /** Logs this account back in, after waiting out a temporary kick. */
  login: () => auth<boolean>("login"),
  /** Matches the server name exactly, ignoring case. */
  connect: (server: string) => auth<ConnectResult>("connect", { server }),
  logout: () => auth<void>("logout"),
};

export type AutoReloginSettings = {
  readonly enabled: boolean;
  /** `null` logs back into the last server. */
  readonly server: string | null;
  /** Up to 300. */
  readonly delaySeconds: number;
  /** Up to 10. */
  readonly retries: number;
  /** From 1 to 600. */
  readonly backoffSeconds: number;
  /** From `backoffSeconds` to 600. */
  readonly backoffCapSeconds: number;
};

/** Set up automatic login after a disconnect. */
export const AutoRelogin = {
  get: () => autoRelogin<AutoReloginSettings>("get"),
  /** Changes only the given fields and returns the settings as stored, with fractions rounded and out-of-range values clamped. */
  update: (patch: Partial<AutoReloginSettings>) =>
    autoRelogin<AutoReloginSettings>("update", patch),
};

export type State = "dead" | "idle" | "combat";
export type Position = { readonly x: number; readonly y: number };
/** Names match regardless of case and surrounding spaces. */
export type FactionQuery = string | { readonly factionId: number };
/**
 * You can pass a faction directly to any function that accepts a {@link FactionQuery}.
 * If you construct one yourself in 0.5.x, set `factionId` and `id` to the same number.
 */
export type Faction = {
  readonly factionId: number;
  readonly name: string;
  readonly rank: number;
  /** Total reputation across all ranks. */
  readonly rep: number;
  /** @deprecated since 0.5.0. Use {@link Faction.factionId} before `id` is removed in 0.6.0. */
  readonly id: number;
};
export type Boost = "gold" | "xp" | "rep" | "classPoints";
export type BoostConfig = {
  /** False pauses using boosts. Registrations stay. */
  readonly enabled: boolean;
};
export type TemporaryOptions = {
  /**
   * Limit this change to the current run, even if the script fails or is forced to stop.
   * Later edits in the app or without this option survive the run. Defaults to `false`.
   */
  readonly temporary?: boolean;
};
export type CellOptions = { readonly cell?: string; readonly pad?: string };
export type PadOptions = { readonly pad?: string };
export type WalkOptions = { readonly speed?: number };
export type RestOptions = { readonly untilFull?: boolean };
export type OutfitOptions = { readonly keepColors?: boolean };
export type Aura = {
  readonly name: string;
  readonly value: number | string | null;
  readonly stack: number;
  readonly category: string | null;
  readonly icon: string | null;
  readonly persistent: boolean;
  /** Full duration in seconds, or `0` when the aura has no timer. */
  readonly duration: number;
  /** Epoch milliseconds when the game's timer runs out. */
  readonly expiresAt: number | null;
};

const getFactions = () => player<readonly Faction[]>("factions");
const getFactionRank = (query: FactionQuery) => player<number>("factionRank", { query });

/** Check your character's status and move around the game. */
export const Player = {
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
  /**
   * Waits to respawn and leaves combat before joining another map. Already in the map, it moves
   * only when `cell` is given.
   */
  joinMap: (map: string, options: CellOptions = {}) =>
    player<boolean>("joinMap", { map, ...options }),
  jumpToCell: (cell: string, options: PadOptions = {}) =>
    player<boolean>("jumpToCell", { cell, ...options }),
  walkTo: (x: number, y: number, options: WalkOptions = {}) =>
    player<boolean>("walkTo", { x, y, ...options }),
  rest: (options: RestOptions = {}) => player<boolean>("rest", options),
  /**
   * Joins the player's room and cell. Waits to respawn first. A player in this room is reached with
   * a jump to their cell, without leaving combat. A character open in another tab on your server is
   * joined directly, even in a private room. Anyone else is reached with `/goto`, which can't reach
   * another server, a locked zone or a full room. Leaves combat before it changes rooms.
   */
  goToPlayer: (username: string) => player<boolean>("goToPlayer", { username }),
  /**
   * Keeps this tab with the player in the background until `stop` or the end of the script. Returns
   * once following has started, without waiting to reach them.
   *
   * A character open in another tab is followed to its server, room and cell. Anyone else can only
   * be followed on your server, and not into a locked zone or a full room. When the player can't be
   * reached, it logs why once and keeps trying. Fights stand down while it moves the tab.
   *
   * Call `stop` before anything else moves the tab, including `Combat.hunt` and `Combat.farm`.
   * `stop` returns once following can no longer move the tab, after any move in flight finishes.
   *
   * Fails the script when this tab isn't logged in, `username` is this tab's character, or this
   * script is already following a player.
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
  /** Use registered boosts automatically. */
  boosts: {
    isActive: (kind: Boost) => player<boolean>("hasBoost", { kind }),
    /**
     * Uses a registered item from the inventory whenever its kind of boost isn't active. Items of
     * the same kind are used in the order they were registered. Registrations last for the
     * session, or just this run with `{ temporary: true }`. Returns `void`. Use `unregister`
     * or `unregisterAll` to remove entries from the session.
     */
    register: (items: readonly ItemQuery[], options?: TemporaryOptions) =>
      boostRegistry<null>("register", { items, temporary: options?.temporary }).pipe(Effect.asVoid),
    unregister: (items: readonly ItemQuery[]) => boostRegistry<void>("unregister", { items }),
    unregisterAll: () => boostRegistry<void>("unregisterAll"),
    getRegistered: () => boostRegistry<readonly ItemQuery[]>("registered"),
    getConfig: () => boostRegistry<BoostConfig>("config"),
    /**
     * Changes the given fields for the session, or just this run with `{ temporary: true }`.
     * Returns the full config in effect, including temporary changes.
     */
    configure: (changes: Partial<BoostConfig>, options?: TemporaryOptions) =>
      boostRegistry<BoostConfig>("configure", { ...changes, temporary: options?.temporary }),
  },
  factions: {
    /** All factions in your reputation list. */
    getAll: getFactions,
    /** Returns `null` if the faction isn't in your reputation list. */
    get: (query: FactionQuery) => player<Faction | null>("faction", { query }),
    /** Returns 0 for an unlisted faction. */
    getRank: getFactionRank,
    /** Total reputation, or 0 for an unlisted faction. */
    getRep: (query: FactionQuery) => player<number>("factionRep", { query }),
    /** Whether you've reached at least `rank` in the faction. Defaults to rank 1. */
    hasRank: (query: FactionQuery, rank = 1) =>
      Effect.map(getFactionRank(query), (current) => current > 0 && current >= rank),
  },
  outfits: {
    getNames: () => player<readonly string[]>("outfits"),
    /**
     * Equips the set's items and shows its look, like pressing Equip Set and then Show Set. Set items
     * in the bank move to the inventory first, and nothing is equipped if one can't.
     */
    equip: (name: string, options: OutfitOptions = {}) =>
      player<boolean>("equipOutfit", { name, ...options }),
    /** Shows the set's look without equipping its items, like pressing Show Set. */
    wear: (name: string, options: OutfitOptions = {}) =>
      player<boolean>("wearOutfit", { name, ...options }),
  },
  /**
   * @deprecated since 0.5.0. Use {@link Player.factions.getAll} before `getFactions` is removed in 0.6.0.
   */
  getFactions,
};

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

/** Inspect the current room and its monsters. */
export const World = {
  getAreaId: () => world<number>("areaId"),
  getRoomNumber: () => world<number | null>("roomNumber"),
  getCells: () => world<readonly string[]>("cells"),
  getCellPads: () => world<readonly string[]>("cellPads"),
  getMonsters: (options: MonsterOptions = {}) => world<readonly Monster[]>("monsters", options),
  getMonster: (query: MonsterQuery) => world<Monster | null>("monster", { query }),
  isMonsterAvailable: (query: MonsterQuery) => world<boolean>("monsterAvailable", { query }),
  getMonsterDrops: (query: MonsterQuery) =>
    world<readonly Drop[] | null>("monsterDrops", { query }),
  setSpawnPoint: (options: CellOptions = {}) => world<boolean>("setSpawnPoint", options),
  getMapItem: (itemId: number) => world<boolean>("mapItem", { itemId }),
  loadSwf: (swf: string) => world<boolean>("loadSwf", { swf }),
  reload: () => world<boolean>("reload"),
};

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
  readonly force?: boolean;
  readonly waitUntilReady?: boolean;
};
/** A number is points, and a string like `"60%"` is a percent of the maximum. */
export type Amount = number | `${number}%`;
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
/** A number is milliseconds, and a string like `"2 seconds"` or `"1.5 minutes"` names its unit. */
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
      /** Defaults to `"stacks"`. A missing aura counts as 0 on either measure. */
      readonly measure?: "stacks" | "value";
    } & Bound<number>);
export type Trigger = {
  /** Matched against combat and server messages, ignoring case and extra spaces. A match casts the skill once, as soon as it's ready, unless 3 seconds pass after the latest match. Matches heard before the cast share it. */
  readonly includes: string;
  readonly skill: Skill;
};
export type PriorityStep = {
  readonly skill: Skill;
  /** Every condition must hold. */
  readonly when?: readonly Condition[];
  /** Holds every skill for this long after this one casts. */
  readonly pauseAfter?: Duration;
};
export type Step = PriorityStep & { readonly onCooldown?: "skip" | "wait" };
export type Profile = {
  readonly onCooldown: "skip" | "wait";
  /** Answered before priority and rotation, and not held by a pause. */
  readonly triggers?: readonly Trigger[];
  /** Checked first on every attempt, top to bottom. They never wait for a cooldown. */
  readonly priority?: readonly PriorityStep[];
  /** Cast in turn from where the last cast left off. `"wait"` holds the turn until that skill's cooldown ends. */
  readonly steps: readonly Step[];
};

export type KillOptions = {
  /** Time between skill attempts. Defaults to 200 ms, and anything under 50 ms counts as 50 ms. */
  readonly skillInterval?: Duration;
  /** Attacked first, in this order, while any is alive in the cell. The kill still ends when its own target dies. */
  readonly targetPriority?: readonly MonsterQuery[];
} & (
  | {
      /** Used in this order, skipping any on cooldown. Defaults to `[1, 2, 3, 4]`. */
      readonly skills?: readonly Skill[];
      readonly profile?: never;
    }
  | {
      /** A saved combat profile's name, or a profile. Saving that profile while the kill runs applies the change. */
      readonly profile: string | Profile;
      readonly skills?: never;
    }
);

export type HuntOptions = {
  /** Picks the cell with the most live matches. Ties go to your own cell. */
  readonly preferMostMatches?: boolean;
};

export type FarmOptions = KillOptions &
  (
    | {
        readonly stayInCell?: false;
        /** Picks the cell with the most live matches. Ties go to your own cell. */
        readonly preferMostMatches?: boolean;
      }
    | {
        /** Fights only in the cell you start in, returning to it after you respawn. */
        readonly stayInCell: true;
        readonly preferMostMatches?: never;
      }
  );

/** Look up players in your room. */
export const Players = {
  getAll: () => players<readonly RoomPlayer[]>("all"),
  get: (username: string) => players<RoomPlayer | null>("get", { username }),
};

/**
 * Fight monsters and automate skill use. While you move to another cell or map, these calls wait for
 * you to arrive before they attack or use a skill.
 */
export const Combat = {
  getTarget: () => combat<Target | null>("target"),
  /** Whether you target a live enemy. In PvP that is a player on another team or a monster hostile to yours. */
  hasTarget: () => combat<boolean>("hasTarget"),
  attack: (query: MonsterQuery) => combat<boolean>("attack", { query }),
  useSkill: (skill: Skill, options: SkillOptions = {}) =>
    combat<boolean>("useSkill", { skill, ...options }),
  canUseSkill: (skill: Skill) => combat<boolean>("canUseSkill", { skill }),
  /** Milliseconds until the skill and the global cooldown are both ready. */
  getSkillCooldown: (skill: Skill) => combat<number>("skillCooldown", { skill }),
  cancelTarget: () => combat<void>("cancelTarget"),
  cancelAutoAttack: () => combat<void>("cancelAutoAttack"),
  /** Jumps between cells until you are out of combat. Returns `false` if you die, log out, or are still in combat after 10 seconds. */
  exit: () => combat<boolean>("exit"),
  /**
   * Waits for a matching monster in the current cell to become attackable, then fights until it dies.
   * Returns `true` on the kill and `false` if the cell has no match, you start moving to another cell or map, you leave the cell or map, or you are out of game.
   */
  kill: (query: MonsterQuery, { skillInterval, profile, ...options }: KillOptions = {}) =>
    combat<boolean>("kill", {
      query,
      ...options,
      skillIntervalMs: millis(skillInterval),
      profile: typeof profile === "object" ? wireProfile(profile) : profile,
    }),
  /**
   * Finds a live match on the map and moves to its cell. Waits for a respawn when all matches are dead.
   * Returns `null` if the map has no match, you start moving to another cell or map or leave the cell or map during the wait, you are out of game, or the move fails.
   */
  hunt: (query: MonsterQuery, options: HuntOptions = {}) =>
    combat<Monster | null>("hunt", { query, ...options }),
  /** Kills matching monsters until you hold the item. Returns `false` if it stops short. */
  farm: (
    monster: MonsterQuery,
    item: ItemAmount,
    { skillInterval, profile, ...options }: FarmOptions = {},
  ) => {
    const { query, quantity = 1 } = itemAmount(item);
    return Effect.map(
      combat<"held" | "gone" | "noRoom" | "capped" | "interrupted">("farm", {
        monster,
        item: query,
        quantity,
        ...options,
        skillIntervalMs: millis(skillInterval),
        profile: typeof profile === "object" ? wireProfile(profile) : profile,
      }),
      (outcome) => {
        if (outcome === "gone") {
          const prey = typeof monster === "string" ? monster : `Monster #${monster.monMapId}`;
          console.warn(`No ${prey} left ${options.stayInCell ? "in this cell" : "on this map"}.`);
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

const itemAmount = (item: ItemAmount, quantity?: number) => {
  if (typeof item === "string") return { query: item, quantity };
  return {
    query: "itemId" in item ? { itemId: item.itemId } : item.name,
    quantity: quantity ?? item.quantity,
  };
};

const itemName = (query: ItemQuery) => (typeof query === "string" ? query : `Item ${query.itemId}`);

export type ItemQuery = string | { readonly itemId: number };
/**
 * The target quantity defaults to one. You can pass a quest or shop requirement directly.
 * When both are present, `itemId` takes precedence over `name`.
 *
 * `contains` and `Items.ensure` use the object's `quantity` unless you override it with a second
 * argument. To check for one, use `Items.contains(row, 1)` or `Items.contains({ itemId: row.itemId })`.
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
  /** Also presses the item's Show, replacing the look the player chose for that slot. Off by default. */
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
 * `enhancement` is the first label the game shows, such as `"lucky"` or `"forge"`, and `special` the
 * second, such as `"spiral carve"`. A trait unique to one enhancement, like `"dauntless"` or `"vim"`,
 * works on its own.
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
/** With a `slot`, the selector must fit that slot. */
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

/** Manage the items your character carries. */
export const Inventory = {
  getItems: () => inventory<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => inventory<Item | null>("item", { query }),
  getQuantity: (query: ItemQuery) => inventory<number>("quantity", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    inventory<boolean>("contains", itemAmount(item, quantity)),
  isEquipped: (query: ItemQuery) => inventory<boolean>("equipped", { query }),
  /** Each pool has this many slots. */
  getSlots: () => inventory<number>("slots"),
  getUsedSlots: (pool: InventoryPool = "bag") => inventory<number>("usedSlots", { pool }),
  getAvailableSlots: (pool: InventoryPool = "bag") => inventory<number>("availableSlots", { pool }),
  equip: (query: ItemQuery, options: EquipOptions = {}) =>
    inventory<boolean>("equip", { query, ...options }),
  /**
   * Equips the highest-level item already carrying the enhancement. A bare `"forge"` needs `slot` or
   * `special`, since every Forge slot shares it.
   */
  equipByEnhancement: (selector: EquipEnhancementSelector, options: EquipOptions = {}) =>
    inventory<boolean>("equipByEnhancement", { ...selector, ...options }),
  unequip: (query: ItemQuery) => inventory<boolean>("unequip", { query }),
  wear: (query: ItemQuery) => inventory<boolean>("wear", { query }),
  use: (query: ItemQuery) => inventory<boolean>("use", { query }),
};

/** Check which temporary items you have. */
export const TempInventory = {
  getItems: () => tempInventory<readonly TempItem[]>("items"),
  getItem: (query: ItemQuery) => tempInventory<TempItem | null>("item", { query }),
  getQuantity: (query: ItemQuery) => tempInventory<number>("quantity", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    tempInventory<boolean>("contains", itemAmount(item, quantity)),
};

const moveEach = (op: "deposit" | "withdraw", queries: readonly ItemQuery[]) =>
  Effect.forEach(queries, (query, index) => {
    const moved = bank<boolean>(op, { query });
    return index === 0 ? moved : Effect.andThen(Effect.sleep("150 millis"), moved);
  });

/** Move items in and out of your bank. */
export const Bank = {
  /** Reads load the bank on first use too. Returns false if it doesn't load. */
  load: () => bank<boolean>("load"),
  getItems: () => bank<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => bank<Item | null>("item", { query }),
  getQuantity: (query: ItemQuery) => bank<number>("quantity", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    bank<boolean>("contains", itemAmount(item, quantity)),
  /** AC items don't take bank slots. */
  getSlots: () => bank<number>("slots"),
  getUsedSlots: () => bank<number>("usedSlots"),
  getAvailableSlots: () => bank<number>("availableSlots"),
  isOpen: () => bank<boolean>("isOpen"),
  open: () => bank<boolean>("open"),
  deposit: (query: ItemQuery) => bank<boolean>("deposit", { query }),
  withdraw: (query: ItemQuery) => bank<boolean>("withdraw", { query }),
  /** Deposits each item in turn, even after one fails. One result per item, in order. */
  depositBatch: (queries: readonly ItemQuery[]) => moveEach("deposit", queries),
  /** Withdraws each item in turn, even after one fails. One result per item, in order. */
  withdrawBatch: (queries: readonly ItemQuery[]) => moveEach("withdraw", queries),
  swap: (inventoryQuery: ItemQuery, bankQuery: ItemQuery) =>
    bank<boolean>("swap", { inventoryQuery, bankQuery }),
};

/** Check your housing inventory. */
export const House = {
  getItems: () => house<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => house<Item | null>("item", { query }),
  getQuantity: (query: ItemQuery) => house<number>("quantity", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    house<boolean>("contains", itemAmount(item, quantity)),
  getSlots: () => house<number>("slots"),
  getUsedSlots: () => house<number>("usedSlots"),
  getAvailableSlots: () => house<number>("availableSlots"),
};

/** Items you own anywhere: temporary items, inventory, house inventory and bank. */
export const Items = {
  /** Whether you own at least the requested amount anywhere. Moves nothing. */
  contains: (item: ItemAmount, quantity?: number) =>
    items<boolean>("contains", itemAmount(item, quantity)),
  /** Withdraws a banked stack even if it falls short. Returns whether you hold the requested amount. */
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
/**
 * `done` means a one-time quest is complete. `waitingForReset` lasts until the next daily,
 * weekly or monthly reset. `locked` means you don't meet the quest's requirements.
 */
export type QuestStatus = "available" | "inProgress" | "done" | "waitingForReset" | "locked";
export type ItemCount = {
  readonly itemId: number;
  readonly name: string;
  readonly quantity: number;
};
/** `choice` rewards need `rewardItemId` when completing. `random` gives one of its group. */
export type QuestRewardKind = "guaranteed" | "choice" | "roll" | "random";
export type QuestReward = ItemCount & {
  readonly maxStack: number;
  readonly kind: QuestRewardKind;
  /** Percent. */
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
/**
 * `silent: true` loads missing quests without opening the quest log, which a modal can block.
 * It defaults to `true` for `Quests.get`, `Quests.hasCompleted` and `Quests.isOnCooldown`, and
 * `false` for actions and batch loads.
 */
export type QuestLoadOptions = { readonly silent?: boolean };
export type CompleteOptions = { readonly turnIns?: number | "max"; readonly rewardItemId?: number };
export type QuestRegistration =
  | number
  | { readonly questId: number; readonly rewardItemId?: number };
export type RegisteredQuest = { readonly questId: number; readonly rewardItemId: number | null };
export type QuestConfig = {
  /** False pauses accepting and completing. Registrations stay. */
  readonly enabled: boolean;
  /** Registered quests' rewards count as registered drops. */
  readonly acceptRewards: boolean;
  /** Registered quests' requirements count as registered drops. */
  readonly acceptRequirements: boolean;
};

type QuestHistory = { readonly completed: boolean; readonly onCooldown: boolean };

const questHistory = (questId: number, options: QuestLoadOptions) =>
  quests<QuestHistory | null>("history", { questId, ...options });

/** Manage quests and automate turn-ins. */
export const Quests = {
  /**
   * Reads a cached quest or loads it silently. Pass `{ silent: false }` to open the quest log
   * when loading a missing quest. Returns `null` if the quest can't be loaded.
   */
  get: (questId: number, options: QuestLoadOptions = {}) =>
    quests<Quest | null>("get", { questId, ...options }),
  /** One result per quest, in order. Missing quests load together, up to 30 per request. */
  loadBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("loadBatch", { questIds, ...options }),
  getAccepted: () => quests<readonly Quest[]>("accepted"),
  isInProgress: (questId: number) => quests<boolean>("inProgress", { questId }),
  isAvailable: (questId: number) => quests<boolean>("available", { questId }),
  canComplete: (questId: number) => quests<boolean>("canComplete", { questId }),
  getMaxTurnIns: (questId: number) => quests<number>("maxTurnIns", { questId }),
  accept: (questId: number, options: QuestLoadOptions = {}) =>
    quests<boolean>("accept", { questId, ...options }),
  /** Loads the quests together, then accepts each in turn. One result per quest, in order. */
  acceptBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("acceptBatch", { questIds, ...options }),
  /**
   * Turns in once by default. Set `turnIns` to `"max"` for as many turn-ins as the quest and
   * your items allow. Item rewards land in the drop list.
   */
  complete: (questId: number, options: CompleteOptions = {}) =>
    quests<boolean>("complete", { questId, ...options }),
  abandon: (questId: number) => quests<boolean>("abandon", { questId }),
  /**
   * Loads a missing quest silently by default. Returns false if the quest has no `slot` or
   * can't be loaded.
   */
  hasCompleted: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.completed ?? false),
  /**
   * True when a daily, weekly or monthly quest is done for now. Loads missing quests silently
   * by default and returns false if the quest can't be loaded.
   */
  isOnCooldown: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.onCooldown ?? false),
  /** Marks the quest done in this client only. False for a quest with no `slot`. */
  fakeComplete: (questId: number, options: QuestLoadOptions = {}) =>
    quests<boolean>("fakeComplete", { questId, ...options }),
  /**
   * Accepts each quest whenever it's available and completes it with as many turn-ins as the items
   * allow. Registering a quest again replaces its `rewardItemId`. Pass just the quest ID to
   * clear the choice. A quest with `choice` rewards isn't completed without one.
   * Registrations last for the session, or just this run with `{ temporary: true }`.
   * Returns `void`. Use `unregister` with quest IDs or `unregisterAll` to remove entries
   * from the session.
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
  /**
   * Changes the given fields for the session, or just this run with `{ temporary: true }`.
   * Returns the full config in effect, including temporary changes.
   */
  configure: (changes: Partial<QuestConfig>, options?: TemporaryOptions) =>
    questRegistry<QuestConfig>("configure", { ...changes, temporary: options?.temporary }),
};

// Installed 0.4 scripts still call load. Keep it out of the public types and enumeration.
Object.defineProperty(Quests, "load", {
  value: (questId: number, options?: QuestLoadOptions) =>
    Effect.map(Quests.loadBatch([questId], options), ([loaded]) => loaded ?? false),
});

/** Rules for drops that aren't registered. `Ac` matches an `Item`'s `coins`, `MemberOnly` its `member`. */
export type DropConfig = {
  /** False pauses accepting and rejecting. Registrations stay. */
  readonly enabled: boolean;
  readonly acceptAc: boolean;
  readonly acceptAcMemberOnly: boolean;
  readonly acceptNonAc: boolean;
  readonly acceptNonAcMemberOnly: boolean;
  /** Rejects every drop that isn't registered or accepted above. */
  readonly rejectOthers: boolean;
};

/** Accept or reject item drops. */
export const Drops = {
  /** Each item's `quantity` is the amount waiting in the drop list. */
  getItems: () => drops<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => drops<Item | null>("item", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    drops<boolean>("contains", itemAmount(item, quantity)),
  /** Also claims a drop the drop list lost or hides, if the client has seen the item. */
  accept: (query: ItemQuery) => drops<boolean>("accept", { query }),
  reject: (query: ItemQuery) => drops<boolean>("reject", { query }),
  /**
   * Accepts these items whenever they're in the drop list. Registrations last for the session,
   * or just this run with `{ temporary: true }`. Returns `void`. Use `unregister` or
   * `unregisterAll` to remove entries from the session.
   */
  register: (items: readonly ItemQuery[], options?: TemporaryOptions) =>
    dropRegistry<null>("register", { items, temporary: options?.temporary }).pipe(Effect.asVoid),
  unregister: (items: readonly ItemQuery[]) => dropRegistry<void>("unregister", { items }),
  unregisterAll: () => dropRegistry<void>("unregisterAll"),
  getRegistered: () => dropRegistry<readonly ItemQuery[]>("registered"),
  getConfig: () => dropRegistry<DropConfig>("config"),
  /**
   * Changes the given fields for the session, or just this run with `{ temporary: true }`.
   * Returns the full config in effect, including temporary changes.
   */
  configure: (changes: Partial<DropConfig>, options?: TemporaryOptions) =>
    dropRegistry<DropConfig>("configure", { ...changes, temporary: options?.temporary }),
};

/**
 * Pass a `ShopItem` directly to select its listing by `shopItemId`, even when several listings
 * share an `itemId`. `canBuy` and `buy` default to one purchase. Use `{ quantity }` for more.
 */
export type ShopItemQuery = ItemQuery | { readonly shopItemId: number };
export type ShopItem = {
  readonly shopItemId: number;
  readonly itemId: number;
  readonly name: string;
  readonly description: string;
  readonly category: string;
  /** How many one purchase gives. */
  readonly quantity: number;
  readonly maxStack: number;
  readonly cost: number;
  /** `cost` is in ACs rather than gold. */
  readonly coins: boolean;
  readonly member: boolean;
  readonly level: number;
  /** Reputation needed with a faction, in the same units as `Faction.rep`. */
  readonly faction: { readonly id: number; readonly name: string; readonly rep: number } | null;
  /** Items a merge shop takes for each purchase. */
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

const wireItemQuery = (query: ItemQuery) =>
  typeof query === "string" ? query : { itemId: query.itemId };

const wireShopItemQuery = (query: ShopItemQuery) =>
  typeof query !== "string" && "shopItemId" in query
    ? { shopItemId: query.shopItemId }
    : wireItemQuery(query);

/** Buy, sell, and enhance items. */
export const Shops = {
  load: (shopId: number) => shops<boolean>("load", { shopId }),
  getCurrent: () => shops<Shop | null>("current"),
  getItems: () => shops<readonly ShopItem[]>("items"),
  getItem: (query: ShopItemQuery) =>
    shops<ShopItem | null>("item", { query: wireShopItemQuery(query) }),
  isOpen: (shopId?: number) => shops<boolean>("isOpen", { shopId }),
  close: (shopId?: number) => shops<boolean>("close", { shopId }),
  canBuy: (query: ShopItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("canBuy", { query: wireShopItemQuery(query), ...options }),
  getMaxBuyQuantity: (query: ShopItemQuery) =>
    shops<number>("maxBuyQuantity", { query: wireShopItemQuery(query) }),
  buy: (query: ShopItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("buy", { query: wireShopItemQuery(query), ...options }),
  /** Sells the whole stack unless `quantity` is given. */
  sell: (query: ItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("sell", { query: wireItemQuery(query), ...options }),
  /**
   * Opens the shop that sells the enhancement, joining /forge or /museum first when the shop is
   * there, and applies the highest level the player can buy, skipping listings locked by level,
   * membership, quest, faction rep, or gold. Returns true without buying when the item already has
   * that enhancement at the best level on offer.
   */
  enhanceItem: (query: ItemQuery, selector: EnhancementSelector) =>
    shops<boolean>("enhanceItem", { query: wireItemQuery(query), ...selector }),
};

/**
 * `"interface-only"` leaves only the interface visible while hiding the map and everyone in it.
 * `"minimal"` also stops drawing the game and holds it at 2 FPS; the game and scripts keep running.
 */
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
  /** `false` hides the death screen ad and keeps the Game Menu's news carousel from opening on its own. */
  readonly ads: boolean;
  /** From 1 to 99. The game's own speed is 8. */
  readonly walkSpeed: number;
  /**
   * The game's current frame rate, from 1 to 60, or `null` before the game loads.
   * Setting 30, 48, 60 or the game's own rate also changes its Max FPS option unless
   * you pass `{ temporary: true }`. Other rates last until the game or Mira changes them.
   * Minimal rendering ignores ordinary frame rate changes and caps even temporary rates
   * at 2 FPS once the world is ready.
   */
  readonly frameRate: number | null;
  /** Shown only to this client. `null` restores the character's own name. */
  readonly customName: string | null;
  /** Shown only to this client. `null` restores the character's own guild. */
  readonly customGuild: string | null;
  /**
   * On by default. Stops attacking a monster from its counter attack warning until the counter fades,
   * and holds skills while Sun's Heat is on you.
   * `Combat.attack`, `useSkill` and `kill` skip a countering monster, and auto attack waits it out.
   */
  readonly antiCounter: boolean;
  /** Clears AFK 1 to 1.5 seconds after the server marks you AFK, so you stay active while idle. */
  readonly antiAfk: boolean;
  /**
   * Walks to the safe side when a boss calls a zone in ledgermayne, moreskulls, ultradage,
   * darkcarnax, astralshrine, queeniona and magnumopus. Does nothing in other maps.
   */
  readonly autoZone: boolean;
};

export type SettingsPatch = Partial<Omit<GameSettings, "frameRate">> & {
  readonly frameRate?: number;
};

/** Read and change client settings. */
export const Settings = {
  get: () => settings<GameSettings>("get"),
  /**
   * Changes only the given fields. Changes outlast the script unless you pass
   * `{ temporary: true }` to limit them to this run. Returns all settings in effect,
   * including temporary changes. Mira rounds fractions and clamps out-of-range values.
   */
  update: (patch: SettingsPatch, options?: TemporaryOptions) =>
    settings<GameSettings>("update", { ...patch, temporary: options?.temporary }),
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
      /** Needs at least one entry. */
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

/** The title defaults to the script's name. */
export type DialogOptions = { readonly title?: string };
export type ConfirmOptions = DialogOptions & {
  readonly confirm?: string;
  readonly cancel?: string;
};
/** `default` fills the box; `placeholder` only hints at what to type. */
export type PromptOptions = DialogOptions & {
  readonly default?: string;
  readonly placeholder?: string;
};

/** Scripts join private rooms instead of public ones when `kind` is `"private"`. */
export type Rooms =
  | { readonly kind: "public" }
  | {
      readonly kind: "private";
      /** 1,001 to 99,999. `null` for a random room on each join. */
      readonly room: number | null;
    };

/** `"relogin"` logs out and back in before restarting, or only restarts when Mira hasn't seen the login. */
export type WatchdogAction = "restart" | "relogin";

export type WatchdogRule = {
  /** `null` while the rule is off. */
  readonly action: WatchdogAction | null;
  /** 1 to 1,440, rounded to whole minutes. */
  readonly minutes: number;
};

/** The options in the Scripts window, saved for the logged-in character. */
export type ScriptOptions = {
  /** Best effort attempt to start or stop the script at your house. */
  readonly safeStartStop: boolean;
  /** Restart the script when the same account reconnects. */
  readonly restartAfterReconnect: boolean;
  readonly rooms: Rooms;
  /** Acts when the script has no kills, drops, quests or map changes for this long. */
  readonly stalled: WatchdogRule;
  /** Acts once the script has run this long. */
  readonly every: WatchdogRule;
};

/** Leave out a field, or a field of a rule, to keep it as stored. */
export type ScriptOptionsPatch = {
  readonly [K in keyof ScriptOptions]?: ScriptOptions[K] extends WatchdogRule
    ? Partial<WatchdogRule>
    : ScriptOptions[K];
};

/** Read inputs and control the current script run. */
export const Script = {
  options: {
    get: () => scriptOptions<ScriptOptions>("get"),
    /** Saves the given fields for the logged-in character and returns the stored options. */
    update: (patch: ScriptOptionsPatch) => scriptOptions<ScriptOptions>("update", patch),
  },
  /** Waits until the user dismisses it. Interrupting the effect closes the dialog. */
  alert: (message: string, { title }: DialogOptions = {}) =>
    ask<null>({ op: "alert", message, title }).pipe(Effect.asVoid),
  /** True when confirmed, false when cancelled. Interrupting the effect closes the dialog. */
  confirm: (message: string, { title, confirm, cancel }: ConfirmOptions = {}) =>
    ask<boolean>({ op: "confirm", message, title, confirm, cancel }),
  /** The text as entered, or null when cancelled. Interrupting the effect closes the dialog. */
  prompt: (message: string, { title, default: initial, placeholder }: PromptOptions = {}) =>
    ask<string | null>({ op: "prompt", message, title, default: initial, placeholder }),
  /** Plays Mira's chime `times` times and waits for the last one to finish. Interrupting the effect cuts it off. */
  beep: (times = 1) => call<null>({ domain: "script", op: "beep", times }).pipe(Effect.asVoid),
  /** The values Mira validated before this run. Pass the exported `inputs` to infer their types. */
  inputs: <const D extends Inputs = Inputs>(_definition?: D): InputValues<D> =>
    inputs.values as InputValues<D>,
  sleep: (duration: Duration) => Effect.sleep(duration),
  /** Aborts when the script is stopped or exits, before cleanup runs, or when it ends. */
  signal: stopping.signal,
  /** Ends the script from any fiber. Cleanup runs first, then the logout, then the tab closes a second later. */
  exit: ({ logout = false, closeTab = false }: ExitOptions = {}): Effect.Effect<never> =>
    Effect.sync(() => {
      exiting.request ??= { logout, closeTab };
      stopping.abort();
    }).pipe(Effect.andThen(Deferred.succeed(exited, undefined)), Effect.andThen(Effect.never)),
};

export type Subscription<A> = {
  /** Waits for the next value. Fails once the subscription is closed, even if it was already waiting. */
  readonly take: () => Effect.Effect<A>;
  /** Ends the subscription now. One left open ends with the script. */
  readonly close: () => Effect.Effect<void>;
};

/** An Effect, or the generator a `function*` returns. */
export type Work<A> =
  | Effect.Effect<A, unknown>
  | Generator<Effect.Effect<unknown, unknown>, A, never>;
export type Handler<A> = (value: A) => Work<unknown>;

export type ClientPacket = {
  readonly from: "client";
  readonly cmd: string;
  /** Excludes the room id. */
  readonly args: readonly string[];
};
export type ServerPacket =
  | {
      readonly from: "server";
      readonly format: "json";
      readonly cmd: string;
      /** The packet's `dataObj`, with `cmd`. */
      readonly data: Readonly<Record<string, unknown>>;
    }
  | {
      readonly from: "server";
      readonly format: "str";
      readonly cmd: string;
      /** Excludes the room id. */
      readonly args: readonly string[];
    };
export type Packet = ClientPacket | ServerPacket;

/** Omitted fields match every packet. */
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
    const id = ++lastFeed;
    const scope = yield* Scope.fork(yield* Effect.scope);
    let pulling: Deferred.Deferred<void> | undefined;
    yield* Scope.provide(
      Effect.acquireRelease(subscribe(id), () =>
        Effect.suspend(() => {
          if (pulling !== undefined) Deferred.doneUnsafe(pulling, Effect.void);
          return feeds<null>("close", { id });
        }),
      ),
      scope,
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
    const take: Effect.Effect<A | Lost> = Effect.suspend(() => {
      if (closed()) return Effect.die(new Error(CLOSED));
      if (buffer.length > 0) return Effect.succeed(buffer.shift() as A | Lost);
      if (pulling !== undefined) return Effect.andThen(pulled(pulling), take);
      const done = Deferred.makeUnsafe<void>();
      pulling = done;
      return Effect.forkIn(pull.pipe(Deferred.into(done)), scope).pipe(
        Effect.andThen(pulled(done)),
        Effect.andThen(take),
      );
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

const run = <A>(work: Work<A>): Effect.Effect<A, unknown> =>
  Effect.isEffect(work) ? work : drive(work);

export type Body<A> = () => Work<A>;

const perform = <A>(body: Body<A>): Effect.Effect<A> =>
  Effect.orDie(Effect.suspend(() => run(body())));

const failingTheScript = <A, E>(effect: Effect.Effect<A, E>): Effect.Effect<A, E> =>
  Effect.onExit(effect, (exit) =>
    Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)
      ? Deferred.failCause(failed, exit.cause)
      : Effect.void,
  );

const listen = <A>(
  take: () => Effect.Effect<A>,
  handler: Handler<A>,
): Effect.Effect<void, never, Scope.Scope> =>
  Effect.forkScoped(
    failingTheScript(
      Effect.forever(Effect.flatMap(take(), (value) => Effect.suspend(() => run(handler(value))))),
    ),
  ).pipe(Effect.asVoid);

export type ForOptions = {
  /** Starts after `trigger` finishes. Waits forever when omitted. */
  readonly timeout?: Duration;
  /** Runs once the subscription is open. Returning false skips the wait. */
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

/** Read and send raw game packets. */
export const Packets = {
  subscribe: <const F extends PacketFilter>(
    filter: F = {} as F,
  ): Effect.Effect<Subscription<PacketFor<F>>, never, Scope.Scope> =>
    Effect.map(openPackets(filter), skipLost),
  /**
   * @example
   * ```ts
   * import { Combat, Packets } from "mira";
   *
   * export default function* () {
   *   yield* Packets.on({ from: "server" }, function* (packet) {
   *     console.log(packet.cmd);
   *   });
   *   while (true) {
   *     if (!(yield* Combat.kill("*"))) return;
   *   }
   * }
   * ```
   */
  on: <const F extends PacketFilter>(
    filter: F,
    handler: Handler<PacketFor<F>>,
  ): Effect.Effect<void, never, Scope.Scope> =>
    Effect.flatMap(openPackets(filter), (feed) => listen(skipLost(feed).take, handler)),
  /** A full `%xt%zm%cmd%room%...%` packet. False when not logged in. */
  sendToServer: (packet: `%xt%zm%${string}%`) => packets<boolean>("sendToServer", { packet }),
  /** The game handles `data` as a json packet from the server. False when not in game. */
  sendToClient: (data: { readonly cmd: string; readonly [key: string]: unknown }) =>
    packets<boolean>("sendToClient", { data }),
};

/** @group Events */
export type GameEvent =
  /** A monster in your room died. */
  | { readonly type: "monsterDeath"; readonly monMapId: number }
  /** An item landed in your drops, waiting to be accepted. */
  | {
      readonly type: "itemDrop";
      readonly itemId: number;
      readonly name: string;
      /** The amount in this drop. */
      readonly quantity: number;
    }
  /** A player went AFK or came back. `self` is you. */
  | {
      readonly type: "afk";
      readonly username: string;
      readonly self: boolean;
      readonly afk: boolean;
    }
  /** `""` is the map's default zone. */
  | { readonly type: "zone"; readonly zone: string }
  /** You joined a map. */
  | { readonly type: "mapJoined"; readonly map: string }
  /** A player jumped to a cell. Walking within a cell doesn't count. */
  | {
      readonly type: "cellChanged";
      readonly username: string;
      readonly self: boolean;
      readonly cell: string;
      readonly pad: string;
    }
  /** Another player entered the room. */
  | { readonly type: "playerJoined"; readonly username: string; readonly self: boolean }
  /** A player left the room. */
  | { readonly type: "playerLeft"; readonly username: string; readonly self: boolean }
  /** The connection to the server dropped. */
  | { readonly type: "logout" }
  /** `"dead"` is a death. `"idle"` is a respawn or leaving combat. */
  | {
      readonly type: "playerState";
      readonly username: string;
      readonly self: boolean;
      readonly state: State;
    }
  /** A monster in your room respawned. */
  | { readonly type: "monsterRespawn"; readonly monMapId: number }
  /** An aura landed on a monster or player. */
  | {
      readonly type: "auraAdded";
      readonly name: string;
      readonly targetType: "monster" | "player";
      /** A monster's `monMapId` or a player's `userId`. */
      readonly targetId: number;
      readonly self: boolean;
      /** Seconds. */
      readonly duration: number | null;
      readonly icon: string | null;
    }
  /** An aura ended on a monster or player. */
  | {
      readonly type: "auraRemoved";
      readonly name: string;
      readonly targetType: "monster" | "player";
      /** A monster's `monMapId` or a player's `userId`. */
      readonly targetId: number;
      readonly self: boolean;
    }
  /** A line a monster says, or a message the server shows you. */
  | { readonly type: "message"; readonly text: string; readonly monMapId: number | null }
  /** An item went straight into your inventory, such as a quest reward or a temporary item. */
  | {
      readonly type: "itemAdded";
      readonly itemId: number;
      readonly name: string;
      readonly quantity: number;
      readonly temp: boolean;
    }
  /** The server accepted a turn-in, whether from a script or the game's quest window. */
  | { readonly type: "questCompleted"; readonly questId: number; readonly name: string };
/** @group Events */
export type EventType = GameEvent["type"];
/** @group Events */
export type EventOf<T extends EventType> = Extract<GameEvent, { readonly type: T }>;
/**
 * `type` picks the event. Other fields must match exactly.
 *
 * @group Events
 */
export type EventFilter<T extends EventType> = { readonly type: T } & Partial<
  Omit<EventOf<T>, "type">
>;

const openEvents = <T extends EventType>(filter: EventFilter<T>) =>
  openFeed<EventOf<T>, EventOf<T>>(
    (id) => {
      const { type, ...fields } = filter;
      const encoded = Object.entries(fields)
        .filter(([, value]) => value !== undefined)
        .map(([key, value]) => [
          key,
          typeof value === "number" ? { number: String(value) } : value,
        ]);
      return events("subscribe", { id, filter: { type, fields: encoded } });
    },
    (event) => event,
  );

/** React to game events as they happen. */
export const Events = {
  /**
   * @example
   * ```ts
   * import { Events } from "mira";
   *
   * export default function* () {
   *   const messages = yield* Events.subscribe({ type: "message" });
   *   const message = yield* messages.take();
   *   console.log(message.text);
   * }
   * ```
   */
  subscribe: <const T extends EventType>(
    filter: EventFilter<T>,
  ): Effect.Effect<Subscription<EventOf<T>>, never, Scope.Scope> =>
    Effect.map(openEvents(filter), skipLost),
  /**
   * @example
   * ```ts
   * import { Combat, Events } from "mira";
   *
   * export default function* () {
   *   yield* Events.on({ type: "itemDrop" }, function* (drop) {
   *     console.log(`dropped ${drop.quantity} ${drop.name}`);
   *   });
   *   while (true) {
   *     if (!(yield* Combat.kill("*"))) return;
   *   }
   * }
   * ```
   */
  on: <const T extends EventType>(
    filter: EventFilter<T>,
    handler: Handler<EventOf<T>>,
  ): Effect.Effect<void, never, Scope.Scope> =>
    Effect.flatMap(openEvents(filter), (feed) => listen(skipLost(feed).take, handler)),
};

export type UntilOptions = {
  /** Defaults to 100 ms. */
  readonly interval?: Duration;
  /** Waits forever when omitted. */
  readonly timeout?: Duration;
};

const poll = (condition: Body<boolean>, interval: Duration) =>
  Effect.gen(function* () {
    while (!(yield* perform(condition))) yield* Effect.sleep(interval);
    return true;
  });

/** Wait for a condition, event, or packet. */
export const Wait = {
  /**
   * Checks right away, then every `interval`. False if `timeout` passes first.
   *
   * @example
   * ```ts
   * import { Player, Wait } from "mira";
   *
   * export default function* () {
   *   if (!(yield* Wait.until(Player.isReady, { timeout: "30 seconds" }))) return;
   * }
   * ```
   */
  until: (
    condition: Body<boolean>,
    { interval = "100 millis", timeout }: UntilOptions = {},
  ): Effect.Effect<boolean> =>
    timeout === undefined
      ? poll(condition, interval)
      : poll(condition, interval).pipe(Effect.timeoutOption(timeout), Effect.map(Option.isSome)),
  /** Null if `trigger` returns false, the timeout passes, or the connection drops. */
  forPacket: <const F extends PacketFilter>(
    filter: F,
    options: ForOptions = {},
  ): Effect.Effect<PacketFor<F> | null> => waitFor(openPackets(filter), options),
  /**
   * Null if `trigger` returns false, the timeout passes, or the connection drops.
   * A `logout` wait returns the event when the connection drops.
   *
   * @example
   * ```ts
   * import { Wait } from "mira";
   *
   * export default function* () {
   *   const death = yield* Wait.forEvent({ type: "monsterDeath" }, { timeout: "1 minute" });
   *   if (death === null) return;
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
  /** Whose house it is when `map` is `"house"`. `joinMap` can't enter a house, and `Player.goToPlayer` can. */
  readonly house: string | null;
  readonly cell: string;
  readonly pad: string;
};

export type SessionStatus = {
  readonly username: string;
  /** The tab running this script. */
  readonly self: boolean;
  /** Null while the tab is offline or not in a map. */
  readonly place: SessionPlace | null;
  /** The name of the script the tab is running. */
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

/** See what your other tabs are doing. */
export const Session = {
  /** Every tab with a character, this one included. */
  getAll: () => session<readonly SessionStatus[]>("all"),
  /** Null when no tab is playing as `username`. */
  get: (username: string) => session<SessionStatus | null>("get", { username }),
  /**
   * The first `take()` returns the current status. Each later one waits for a change and returns
   * only the newest, skipping any in between. Null means no tab is playing as `username`.
   *
   * @example
   * ```ts
   * import { Player, Session } from "mira";
   *
   * export default function* () {
   *   const leader = yield* Session.subscribe("Leader");
   *   while (true) {
   *     const place = (yield* leader.take())?.place;
   *     if (place == null) continue;
   *     const area = place.room === null ? place.map : `${place.map}-${place.room}`;
   *     yield* Player.joinMap(area, { cell: place.cell, pad: place.pad });
   *   }
   * }
   * ```
   */
  subscribe: (username: string): Effect.Effect<Subscription<SessionStatus | null>> =>
    Effect.sync(() => subscribeSession(username)),
  /**
   * Runs `handler` with the current status, then after each change. Changes made while it runs
   * reach it once, as the newest status.
   */
  on: (
    username: string,
    handler: Handler<SessionStatus | null>,
  ): Effect.Effect<void, never, Scope.Scope> =>
    Effect.suspend(() => {
      const changed = watchSession(username);
      return listen(() => changed, handler);
    }),
};

/**
 * Reads and changes game state the rest of the API doesn't cover. Paths are dot-separated and start
 * at the game object, so `world.monsters.0` is the first monster. Values cross as JSON, so read the
 * fields you need: reading a value that holds a display object, like `world.myAvatar` with its
 * `pMC`, or that refers back to itself throws.
 *
 * A path that breaks before its last part also throws, and so does game code that throws. Check a
 * path with `isNull` first when it might not exist.
 *
 * @example
 * ```ts
 * import { Flash } from "mira";
 *
 * export default function* () {
 *   const map = yield* Flash.get<string>("world.strMapName");
 *   if (!(yield* Flash.isNull("world.myAvatar.pMC"))) {
 *     yield* Flash.call("world.moveToCell", "Enter", "Spawn");
 *   }
 * }
 * ```
 */
export const Flash = {
  /**
   * Null when the value is null, or when a dynamic object or Array lacks the last part. Reading
   * past the end of a Vector or a member a class doesn't declare throws.
   */
  get: <A = Json>(path: string) => flash<A | null>("get", { path }),
  /** Like `get`, but starts at the game's class, for its static members. */
  getStatic: <A = Json>(path: string) => flash<A | null>("getStatic", { path }),
  /** True when `path`, or any part of it, is null or missing. */
  isNull: (path: string) => flash<boolean>("isNull", { path }),
  /** Objects and arrays reach the game as AS3 objects and arrays. */
  set: (path: string, value: Json) => flash<void>("set", { path, value }),
  /**
   * Calls the function at `path` with the object before it as `this`. A call that sends you to
   * another cell or map returns before you arrive, and fights wait until you do.
   */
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
  /** Starts at 1 and follows the order of the config's `players`. */
  readonly number: number;
  readonly size: number;
  readonly room: number;
  readonly players: readonly string[];
};

export type ArmyStepOptions = {
  /** If the other players haven't all arrived by then, the army ends. Without it, the step waits forever. */
  readonly timeout?: Duration | undefined;
};

export type ArmyUntilOptions = ArmyStepOptions & {
  /** Rounds of `work` start at least this far apart. Defaults to 500 ms. */
  readonly interval?: Duration;
};

export type ArmyMapOptions = CellOptions & ArmyStepOptions;

export type ArmyUntil = {
  readonly done: Body<boolean>;
  readonly work: Body<unknown>;
};

export type ArmyTurns = {
  readonly players: readonly number[];
  readonly turn: Body<boolean>;
};

export type Rotation = { readonly stop: () => Effect.Effect<void> };

export type LoopTauntTarget = {
  readonly target: MonsterQuery;
  /** Army player numbers, in turn order. */
  readonly players: readonly number[];
  /**
   * `"focus"` casts each time the target's Focus wears off. `{ includes }` casts each time a combat
   * or server message with that text appears, ignoring case and extra spaces. A match within a
   * second of the last counted one is a copy of the same message and casts nothing.
   */
  readonly on: "focus" | { readonly includes: string };
  /**
   * Runs on the player whose turn it is, right before the cast. True passes the turn to the next
   * player, and so does taking longer than 1 second.
   */
  readonly skipWhen?: Body<boolean>;
};

/**
 * Groups of targets in priority order. Only the first group with a living target taunts, all of its
 * targets at once. A player can have one target per group, and every target must be a different
 * monster in the cell.
 */
export type LoopTauntPlan = readonly (readonly LoopTauntTarget[])[];

// The game can leave the consumable slot broken after a class change. Equipping safeClass and
// safePot first, then safePot again after class, is a workaround meant to restore it.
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

function start(name: string): Effect.Effect<ArmyInfo>;
function start(
  name: string,
  options: { readonly timeout: Duration },
): Effect.Effect<ArmyInfo | null>;
function start(
  name: string,
  { timeout }: { readonly timeout?: Duration } = {},
): Effect.Effect<ArmyInfo | null> {
  return army<ArmyInfo | null>("start", { name, timeoutMs: millis(timeout) }).pipe(
    Effect.map((info) => {
      if (info !== null) joined = info;
      return info;
    }),
  );
}

const sync = (label: string, { timeout }: ArmyStepOptions = {}): Effect.Effect<void> =>
  Effect.asVoid(army<null>("sync", { label, timeoutMs: millis(timeout) }));

const gather = <A extends Json>(
  label: string,
  value: A,
  { timeout }: ArmyStepOptions = {},
): Effect.Effect<readonly A[]> =>
  army<readonly A[]>("gather", { label, value, timeoutMs: millis(timeout) });

const until = (
  label: string,
  { done, work }: ArmyUntil,
  { interval = "500 millis", timeout }: ArmyUntilOptions = {},
): Effect.Effect<void> =>
  Effect.gen(function* () {
    let last = yield* perform(done);
    if (yield* army<boolean>("until", { label, done: last })) return;
    const round = Effect.gen(function* () {
      yield* Effect.all([perform(work), Effect.sleep(interval)], { concurrency: 2 });
      const now = yield* perform(done);
      if (now === last) return;
      last = now;
      yield* army<boolean>("report", { done: now });
    });
    yield* Effect.raceFirst(
      army<null>("settle", { timeoutMs: millis(timeout) }),
      Effect.forever(round),
    );
  });

const joinMap = (map: string, { timeout, ...cell }: ArmyMapOptions = {}): Effect.Effect<boolean> =>
  Effect.gen(function* () {
    const label = `joinMap ${map}`;
    yield* sync(label, { timeout });
    const room = joined?.room;
    const arrived =
      room !== undefined &&
      (yield* Player.joinMap(`${map}-${room}`, cell)) &&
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
    const gear = yield* army<Gear>("gear", { name });
    let equipped = true;
    for (const field of GEAR) {
      const item = gear[field];
      if (item !== null) equipped = (yield* Inventory.equip(item)) && equipped;
    }
    for (const pot of gear.pots ?? []) equipped = (yield* drink(pot)) && equipped;
    if (gear.scroll !== null) equipped = (yield* Inventory.equip(gear.scroll)) && equipped;
    return (yield* gather(`equipSet ${name}`, equipped, { timeout })).every(Boolean);
  });

const takeTurns = (label: string, { players, turn }: ArmyTurns): Effect.Effect<Rotation> =>
  Effect.gen(function* () {
    if (!(yield* army<boolean>("rotate", { label, players }))) return { stop: () => Effect.void };
    const taking = Effect.gen(function* () {
      let acted: boolean | null = null;
      while (true) {
        yield* army<null>("turn", { label, acted });
        acted = yield* perform(turn);
      }
    });
    const fiber = yield* Effect.forkDetach(
      failingTheScript(Effect.ensuring(taking, army<null>("leave", { label }))),
    );
    return { stop: () => Fiber.interrupt(fiber) };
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
    yield* follow<null>("start", { username });
    const leader = username.trim();
    const following = Effect.gen(function* () {
      while (true) {
        const why = yield* follow<Unreachable | null>("next");
        if (why === null) return;
        console.warn(unreachable(leader, why));
      }
    });
    const fiber = yield* Effect.forkDetach(failingTheScript(following));
    let stopping: Fiber.Fiber<null> | undefined;
    return {
      stop: () =>
        Effect.gen(function* () {
          stopping ??= yield* Effect.forkDetach(follow<null>("stop"));
          yield* Fiber.join(stopping);
          yield* Fiber.await(fiber);
        }),
    };
  });

const loopTaunt = (
  plan: LoopTauntPlan,
  { timeout }: ArmyStepOptions = {},
): Effect.Effect<Rotation> =>
  Effect.gen(function* () {
    const targets = plan.flat();
    yield* army<null>("loopTaunt", {
      plan: plan.map((group) =>
        group.map(({ target, players, on, skipWhen }) => ({
          target,
          players,
          on: on === "focus" ? { type: "focus" } : { type: "message", includes: on.includes },
          skips: skipWhen !== undefined,
        })),
      ),
      timeoutMs: millis(timeout),
    });
    const taunting = Effect.gen(function* () {
      let answered: { readonly lease: number; readonly cast: boolean } | null = null;
      while (true) {
        const turn: TauntTurn | null = yield* army<TauntTurn | null>("tauntTurn", { answered });
        if (turn === null) return;
        const skipWhen: Body<boolean> | undefined = targets[turn.assignment]?.skipWhen;
        const skip: boolean =
          skipWhen !== undefined &&
          Option.getOrElse(
            yield* perform(skipWhen).pipe(Effect.timeoutOption("1 second")),
            () => true,
          );
        answered = { lease: turn.lease, cast: !skip };
      }
    });
    const fiber = yield* Effect.forkDetach(
      failingTheScript(Effect.ensuring(taunting, army<null>("tauntLeave"))),
    );
    return { stop: () => Fiber.interrupt(fiber) };
  });

/** Coordinate multiple accounts running the same script. */
export const Army = {
  /** Reads `~/Mira/armies/<name>.yaml` and waits until every player in it has started. */
  start,
  sync,
  /** Values come back in player order. */
  gather,
  /**
   * Every player runs `work` in rounds until `done` is true for all of them at the same time.
   * Players that are done keep working.
   */
  until,
  /** Joins `<map>-<room>`. Every player gets false if any player didn't get into the room. */
  joinMap,
  /**
   * Equips this player's gear for the set. Every player gets false if any player couldn't equip
   * all of theirs.
   */
  equipSet,
  /**
   * Runs `turn` on one player at a time, in `players` order, until `stop` or the end of the
   * script. `turn` returns whether it acted. Players not listed take no turns.
   */
  takeTurns,
  /**
   * Keeps targets taunted with Scroll of Enrage, which each listed player needs equipped. Every
   * player calls it with the same plan, and it starts once they all have. Turns run in the
   * background until `stop`, the end of the script, or this player leaving the map. A player that
   * is dead, cooling down, skipping, or moving to another cell or map passes the turn on, and a
   * respawned target starts again with its first player.
   */
  loopTaunt,
};
