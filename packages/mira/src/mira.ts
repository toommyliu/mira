/** @module mira */
import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Durations from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Scope from "effect/Scope";

import { drive, type Yielded } from "./drive.ts";
import { inputs } from "./inputs.ts";
import { publishStatus } from "./native.ts";
import { background, exited, exiting, failed, stopping } from "./run.ts";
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

export const Auth = {
  isLoggedIn: () => auth<boolean>("loggedIn"),
  getUsername: () => auth<string | null>("username"),
  getServer: () => auth<string | null>("server"),
  getServers: () => auth<readonly Server[]>("servers"),
  /** Waits for a temporary kick to expire. */
  login: () => auth<boolean>("login"),
  /** Server names are case-insensitive. */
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

export const AutoRelogin = {
  get: () => autoRelogin<AutoReloginSettings>("get"),
  /** Changes stay in this tab after the script ends. Returns normalized settings. */
  update: (patch: Partial<AutoReloginSettings>) =>
    autoRelogin<AutoReloginSettings>("update", patch),
};

export type State = "dead" | "idle" | "combat";
export type Position = { readonly x: number; readonly y: number };
/** Names ignore case and surrounding spaces. */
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
  /** Disabling boosts keeps your registrations. */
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
  /** Seconds, or `0` for untimed auras. */
  readonly duration: number;
  /** Expiration in Unix milliseconds, or `null` for untimed auras. */
  readonly expiresAt: number | null;
};

const getFactionRank = (query: FactionQuery) => player<number>("factionRank", { query });

export const Player = {
  /** Requires a loaded world, character, and inventory. */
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
  joinMap: (map: string, options: CellOptions = {}) =>
    player<boolean>("joinMap", { map, ...options }),
  jumpToCell: (cell: string, options: PadOptions = {}) =>
    player<boolean>("jumpToCell", { cell, ...options }),
  walkTo: (x: number, y: number, options: WalkOptions = {}) =>
    player<boolean>("walkTo", { x, y, ...options }),
  /** Use `{ untilFull: true }` to wait for full HP and MP. */
  rest: (options: RestOptions = {}) => player<boolean>("rest", options),
  /** The player must be on your server. Mira can join another tab's private room. */
  goToPlayer: (username: string) => player<boolean>("goToPlayer", { username }),
  /**
   * Only other Mira tabs can be followed across servers.
   * Returns before arrival and retries until stopped. `stop()` waits for pending moves.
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
    getAll: () => player<readonly Faction[]>("factions"),
    get: (query: FactionQuery) => player<Faction | null>("faction", { query }),
    /** Returns `0` for an unlisted faction. */
    getRank: getFactionRank,
    /** Returns total reputation across ranks, or `0` for an unlisted faction. */
    getRep: (query: FactionQuery) => player<number>("factionRep", { query }),
    /** Checks for rank 1 or higher by default. */
    hasRank: (query: FactionQuery, rank = 1) =>
      Effect.map(getFactionRank(query), (current) => current > 0 && current >= rank),
  },
  outfits: {
    getNames: () => player<readonly string[]>("outfits"),
    /** Withdraws banked items first. If any withdrawal fails, nothing is equipped. */
    equip: (name: string, options: OutfitOptions = {}) =>
      player<boolean>("equipOutfit", { name, ...options }),
    /** Changes appearance only. */
    wear: (name: string, options: OutfitOptions = {}) =>
      player<boolean>("wearOutfit", { name, ...options }),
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
  getMonsters: (options: MonsterOptions = {}) => world<readonly Monster[]>("monsters", options),
  /** Prefers a match in your cell. */
  getMonster: (query: MonsterQuery) => world<Monster | null>("monster", { query }),
  isMonsterAvailable: (query: MonsterQuery) => world<boolean>("monsterAvailable", { query }),
  /** Only works for monsters in your cell. */
  getMonsterDrops: (query: MonsterQuery) =>
    world<readonly Drop[] | null>("monsterDrops", { query }),
  setSpawnPoint: (options: CellOptions = {}) => world<boolean>("setSpawnPoint", options),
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
  /** Waits for both the skill and global cooldowns. */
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
/** Numbers are milliseconds. */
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
      /** Defaults to `"stacks"`. A missing aura counts as zero. */
      readonly measure?: "stacks" | "value";
    } & Bound<number>);
export type Trigger = {
  /**
   * Matches combat or server text regardless of case or extra spaces.
   * The skill can fire once within 3 seconds of the latest match.
   */
  readonly includes: string;
  readonly skill: Skill;
};
export type PriorityStep = {
  readonly skill: Skill;
  /** Every condition must hold. */
  readonly when?: readonly Condition[];
  /** Pauses priority and rotation skills, but allows triggers. */
  readonly pauseAfter?: Duration;
};
export type Step = PriorityStep & { readonly onCooldown?: "skip" | "wait" };
export type Profile = {
  /** `"wait"` holds the current step until its cooldown ends. */
  readonly onCooldown: "skip" | "wait";
  /** Triggers take precedence over priority skills. */
  readonly triggers?: readonly Trigger[];
  /** The first ready match takes precedence over the rotation. */
  readonly priority?: readonly PriorityStep[];
  readonly steps: readonly Step[];
};

export type KillOptions = {
  /** Defaults to 200 ms. Minimum 50 ms. */
  readonly skillInterval?: Duration;
  /** These targets take priority, but the fight ends when the original target dies. */
  readonly targetPriority?: readonly MonsterQuery[];
} & (
  | {
      /** Defaults to `[1, 2, 3, 4]`. Skips skills on cooldown. */
      readonly skills?: readonly Skill[];
      readonly profile?: never;
    }
  | {
      /** Changes to a named profile apply mid-fight. */
      readonly profile: string | Profile;
      readonly skills?: never;
    }
);

export type HuntOptions = {
  /** Prefers the cell with the most live matches. Your cell wins ties. */
  readonly preferMostMatches?: boolean;
};

export type FarmOptions = KillOptions &
  (
    | {
        readonly stayInCell?: false;
        /** Prefers the cell with the most live matches. Your cell wins ties. */
        readonly preferMostMatches?: boolean;
      }
    | {
        /** Returns to the starting cell after respawn. */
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
  /** Only living enemies count, including hostile players in PvP. */
  hasTarget: () => combat<boolean>("hasTarget"),
  attack: (query: MonsterQuery) => combat<boolean>("attack", { query }),
  useSkill: (skill: Skill, options: SkillOptions = {}) =>
    combat<boolean>("useSkill", { skill, ...options }),
  canUseSkill: (skill: Skill) => combat<boolean>("canUseSkill", { skill }),
  /** Milliseconds remaining, including the global cooldown. */
  getSkillCooldown: (skill: Skill) => combat<number>("skillCooldown", { skill }),
  cancelTarget: () => combat<void>("cancelTarget"),
  cancelAutoAttack: () => combat<void>("cancelAutoAttack"),
  /** May change cells. Gives up after 10 seconds. */
  exit: () => combat<boolean>("exit"),
  /** Waits for respawns. Returns `false` if interrupted or your cell has no match. */
  kill: (query: MonsterQuery, { skillInterval, profile, ...options }: KillOptions = {}) =>
    combat<boolean>("kill", {
      query,
      ...options,
      skillIntervalMs: millis(skillInterval),
      profile: typeof profile === "object" ? wireProfile(profile) : profile,
    }),
  /**
   * Moves to a match on this map without attacking. Waits if all matches are dead.
   * Returns `null` if no match exists or you can't reach it.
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
  hunt: (query: MonsterQuery, options: HuntOptions = {}) =>
    combat<Monster | null>("hunt", { query, ...options }),
  /**
   * Withdraws banked items and farms the remaining quantity across the map.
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
 * Accepts quest and shop requirements. `itemId` takes precedence over `name`.
 * Quantity defaults to 1. An explicit argument overrides `quantity`.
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
 * Use the labels shown in your inventory. Unique traits such as `"vim"` or `"valiance"` work on
 * their own, so `{ enhancement: "valiance" }` and `{ enhancement: "forge", special: "valiance" }`
 * select the same special. Plain `"forge"` has no special.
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
  getItem: (query: ItemQuery) => inventory<Item | null>("item", { query }),
  getQuantity: (query: ItemQuery) => inventory<number>("quantity", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    inventory<boolean>("contains", itemAmount(item, quantity)),
  isEquipped: (query: ItemQuery) => inventory<boolean>("equipped", { query }),
  /** Capacity per inventory pool. */
  getSlots: () => inventory<number>("slots"),
  getUsedSlots: (pool: InventoryPool = "bag") => inventory<number>("usedSlots", { pool }),
  getAvailableSlots: (pool: InventoryPool = "bag") => inventory<number>("availableSlots", { pool }),
  equip: (query: ItemQuery, options: EquipOptions = {}) =>
    inventory<boolean>("equip", { query, ...options }),
  /**
   * Equips the highest-level match in your inventory. With `"forge"`, specify a `slot` or `special`.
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
    inventory<boolean>("equipByEnhancement", { ...selector, ...options }),
  unequip: (query: ItemQuery) => inventory<boolean>("unequip", { query }),
  wear: (query: ItemQuery) => inventory<boolean>("wear", { query }),
  use: (query: ItemQuery) => inventory<boolean>("use", { query }),
};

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

export const Bank = {
  /** @deprecated Since 0.6.0. Use {@link Bank.open} before removal in 0.7.0. */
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
  /** Returns one result per item in order, even after a failure. */
  depositBatch: (queries: readonly ItemQuery[]) => moveEach("deposit", queries),
  /** Returns one result per item in order, even after a failure. */
  withdrawBatch: (queries: readonly ItemQuery[]) => moveEach("withdraw", queries),
  swap: (inventoryQuery: ItemQuery, bankQuery: ItemQuery) =>
    bank<boolean>("swap", { inventoryQuery, bankQuery }),
};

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

/** Includes inventory, temporary items, house inventory, and bank. */
export const Items = {
  /** Checks for one stack of the requested size or larger. */
  contains: (item: ItemAmount, quantity?: number) =>
    items<boolean>("contains", itemAmount(item, quantity)),
  /** Withdraws the banked stack. Returns `false` if you still need more. */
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
/** A `choice` requires `rewardItemId`. A `random` group gives one reward. */
export type QuestRewardKind = "guaranteed" | "choice" | "roll" | "random";
export type QuestReward = ItemCount & {
  readonly maxStack: number;
  readonly kind: QuestRewardKind;
  /** Percentage. */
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
 * Use `silent: true` to keep the quest log closed.
 * Only `get`, `hasCompleted`, and `isOnCooldown` default to silent.
 */
export type QuestLoadOptions = { readonly silent?: boolean };
export type CompleteOptions = { readonly turnIns?: number; readonly rewardItemId?: number };
export type QuestRegistration =
  | number
  | { readonly questId: number; readonly rewardItemId?: number };
export type RegisteredQuest = { readonly questId: number; readonly rewardItemId: number | null };
export type QuestConfig = {
  /** Disabling quest automation keeps your registrations. */
  readonly enabled: boolean;
  /** Picks up rewards from registered quests. */
  readonly acceptRewards: boolean;
  /** Picks up items required by registered quests. */
  readonly acceptRequirements: boolean;
};

type QuestHistory = { readonly completed: boolean; readonly onCooldown: boolean };

const questHistory = (questId: number, options: QuestLoadOptions) =>
  quests<QuestHistory | null>("history", { questId, ...options });

export const Quests = {
  get: (questId: number, options: QuestLoadOptions = {}) =>
    quests<Quest | null>("get", { questId, ...options }),
  /** Results follow the order of `questIds`. */
  loadBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("loadBatch", { questIds, ...options }),
  getAccepted: () => quests<readonly Quest[]>("accepted"),
  isInProgress: (questId: number) => quests<boolean>("inProgress", { questId }),
  /** Returns `false` for unloaded quests. Load with {@link Quests.get} first. */
  isAvailable: (questId: number) => quests<boolean>("available", { questId }),
  canComplete: (questId: number) => quests<boolean>("canComplete", { questId }),
  /** @deprecated Since 0.6.0. Use {@link Quests.canComplete} before removal in 0.7.0. */
  getMaxTurnIns: (questId: number) => quests<number>("maxTurnIns", { questId }),
  /** Returns `true` for quests already in progress. */
  accept: (questId: number, options: QuestLoadOptions = {}) =>
    quests<boolean>("accept", { questId, ...options }),
  /** Results follow the order of `questIds`. */
  acceptBatch: (questIds: readonly number[], options: QuestLoadOptions = {}) =>
    quests<readonly boolean[]>("acceptBatch", { questIds, ...options }),
  /**
   * Defaults to the maximum. Set `turnIns` for an exact count.
   * Item rewards may need pickup through {@link Drops.accept}.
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
    quests<boolean>("complete", { questId, ...options }),
  abandon: (questId: number) => quests<boolean>("abandon", { questId }),
  /** Returns `false` for quests without a `slot`. */
  hasCompleted: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.completed ?? false),
  /** Checks if a recurring quest is waiting for its next reset. */
  isOnCooldown: (questId: number, options: QuestLoadOptions = {}) =>
    Effect.map(questHistory(questId, options), (history) => history?.onCooldown ?? false),
  /** Only affects this client. Requires a quest with a `slot`. */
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

// Dailies installed with Mira 0.4.0 still call Quests.load after an app update.
Object.defineProperty(Quests, "load", {
  value: (questId: number, options?: QuestLoadOptions) =>
    Effect.map(Quests.loadBatch([questId], options), ([loaded]) => loaded ?? false),
});

/** Acceptance rules apply to unregistered drops. */
export type DropConfig = {
  /** Disabling pickup and rejection keeps your registrations. */
  readonly enabled: boolean;
  readonly acceptAc: boolean;
  readonly acceptAcMemberOnly: boolean;
  readonly acceptNonAc: boolean;
  readonly acceptNonAcMemberOnly: boolean;
  /** Rejects unregistered drops that match no acceptance rule. */
  readonly rejectOthers: boolean;
};

export const Drops = {
  getItems: () => drops<readonly Item[]>("items"),
  getItem: (query: ItemQuery) => drops<Item | null>("item", { query }),
  contains: (item: ItemAmount, quantity?: number) =>
    drops<boolean>("contains", itemAmount(item, quantity)),
  /** Can claim a hidden drop if the client has already seen the item. */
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

/** Pass a {@link ShopItem} to distinguish listings that share an `itemId`. */
export type ShopItemQuery = ItemQuery | { readonly shopItemId: number };
export type ShopItem = {
  readonly shopItemId: number;
  readonly itemId: number;
  readonly name: string;
  readonly description: string;
  readonly category: string;
  /** Number of items per purchase. */
  readonly quantity: number;
  readonly maxStack: number;
  readonly cost: number;
  /** `true` for AC prices, `false` for gold. */
  readonly coins: boolean;
  readonly member: boolean;
  readonly level: number;
  /** Required reputation in total points. */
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

const wireItemQuery = (query: ItemQuery) =>
  typeof query === "string" ? query : { itemId: query.itemId };

const wireShopItemQuery = (query: ShopItemQuery) =>
  typeof query !== "string" && "shopItemId" in query
    ? { shopItemId: query.shopItemId }
    : wireItemQuery(query);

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
  /** `quantity` counts items and defaults to 1. */
  buy: (query: ShopItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("buy", { query: wireShopItemQuery(query), ...options }),
  /** Sells the whole stack unless `quantity` is given. */
  sell: (query: ItemQuery, options: QuantityOptions = {}) =>
    shops<boolean>("sell", { query: wireItemQuery(query), ...options }),
  /**
   * Applies the highest level you can buy. May move you to `/forge` or `/museum`.
   * Returns `true` if the item already has the best available level.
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
    shops<boolean>("enhanceItem", { query: wireItemQuery(query), ...selector }),
};

/**
 * `"interface-only"` hides the world. `"minimal"` hides the whole game, caps it at 2 FPS,
 * and skips cutscenes without changing `skipCutscenes`. Scripts continue in both modes.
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
  /** Controls the death screen ad and automatic news carousel. */
  readonly ads: boolean;
  /** Accepts 1–99. The game's default is 8. */
  readonly walkSpeed: number;
  /**
   * The game's current frame rate, from 1 to 60, or `null` before the game loads.
   * Setting 30, 48, 60 or the game's own rate also changes its Max FPS option unless
   * you pass `{ temporary: true }`. Other rates last until the game or Mira changes them.
   * Minimal rendering ignores ordinary frame rate changes and caps even temporary rates
   * at 2 FPS once the world is ready.
   */
  readonly frameRate: number | null;
  /** Visible only to you. `null` restores your name. */
  readonly customName: string | null;
  /** Visible only to you. `null` restores your guild. */
  readonly customGuild: string | null;
  /** Avoids countering monsters and pauses skills during Sun's Heat. Enabled by default. */
  readonly antiCounter: boolean;
  /** Clears AFK after 1–1.5 seconds. */
  readonly antiAfk: boolean;
  /**
   * Moves you to the safe zone in `ledgermayne`, `moreskulls`, `ultradage`, `darkcarnax`,
   * `astralshrine`, `queeniona`, and `magnumopus`.
   */
  readonly autoZone: boolean;
};

export type SettingsPatch = Partial<Omit<GameSettings, "frameRate">> & {
  readonly frameRate?: number;
};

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
export type PromptOptions = DialogOptions & {
  readonly default?: string;
  readonly placeholder?: string;
};

/** A room number in the map name, such as `"battleon-1234"`, overrides this setting. */
export type Rooms =
  | { readonly kind: "public" }
  | {
      readonly kind: "private";
      /** Use 1,001–99,999 or `null` for a random private room. */
      readonly room: number | null;
    };

/** Without login details, `"relogin"` falls back to `"restart"`. */
export type WatchdogAction = "restart" | "relogin";

export type WatchdogRule = {
  /** Set to `null` to disable the rule. */
  readonly action: WatchdogAction | null;
  /** 1 to 1,440, rounded to whole minutes. */
  readonly minutes: number;
};

/** Saved per character in the Scripts window. */
export type ScriptOptions = {
  /** Tries to return home when the script starts or stops. */
  readonly safeStartStop: boolean;
  readonly restartAfterReconnect: boolean;
  readonly rooms: Rooms;
  /** Time without kills, drops, quest activity, or map changes. */
  readonly stalled: WatchdogRule;
  readonly every: WatchdogRule;
};

/** Omitted fields keep their values, including those inside watchdog rules. */
export type ScriptOptionsPatch = {
  readonly [K in keyof ScriptOptions]?: ScriptOptions[K] extends WatchdogRule
    ? Partial<WatchdogRule>
    : ScriptOptions[K];
};

export const Script = {
  options: {
    get: () => scriptOptions<ScriptOptions>("get"),
    /** Saves the given fields for the logged-in character and returns the stored options. */
    update: (patch: ScriptOptionsPatch) => scriptOptions<ScriptOptions>("update", patch),
  },
  alert: (message: string, { title }: DialogOptions = {}) =>
    ask<null>({ op: "alert", message, title }).pipe(Effect.asVoid),
  confirm: (message: string, { title, confirm, cancel }: ConfirmOptions = {}) =>
    ask<boolean>({ op: "confirm", message, title, confirm, cancel }),
  /** Cancel returns `null`. Submitting an empty field returns `""`. */
  prompt: (message: string, { title, default: initial, placeholder }: PromptOptions = {}) =>
    ask<string | null>({ op: "prompt", message, title, default: initial, placeholder }),
  /** Shown in Mira and on paired dashboards. `null` clears it. */
  status: (message: string | null) => Effect.sync(() => publishStatus(message)),
  beep: (times = 1) => call<null>({ domain: "script", op: "beep", times }).pipe(Effect.asVoid),
  /**
   * Call without `yield*`. Pass the exported `inputs` to infer the return type.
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
  /** Aborts when the run ends. On stop or {@link Script.exit}, it fires before cleanup. */
  signal: stopping.signal,
  /** Ends the entire run, even from a handler. Cleanup precedes logout and tab closure. */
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
  /** Closing the subscription fails pending and future calls. */
  readonly take: () => Effect.Effect<A>;
  /** Subscriptions close automatically when the script ends. */
  readonly close: () => Effect.Effect<void>;
};

export type Work<A, RunScope extends Scope.Scope = Scope.Scope> =
  | Effect.Effect<A, unknown, RunScope>
  | Generator<Effect.Effect<unknown, unknown, RunScope>, A, never>;

export type Listener = {
  /** Interrupts the current handler and waits for cleanup. */
  readonly stop: () => Effect.Effect<void>;
};

export type Handler<A> = (value: A, listener: Listener) => Work<unknown>;

export type ClientPacket = {
  readonly from: "client";
  readonly cmd: string;
  /** Excludes the room ID. */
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
      /** Excludes the room ID. */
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
  take: Effect.Effect<A>,
  handler: Handler<A>,
  close: Effect.Effect<void> = Effect.void,
): Effect.Effect<Listener, never, Scope.Scope> =>
  Effect.gen(function* () {
    const listener: Listener = {
      stop: () =>
        Effect.withFiber((current) =>
          Effect.ensuring(current === fiber ? Effect.interrupt : Fiber.interrupt(fiber), close),
        ),
    };
    const loop = Effect.forever(
      Effect.flatMap(take, (value) => Effect.suspend(() => run(handler(value, listener)))),
    );
    const fiber = yield* Effect.forkScoped(failingTheScript(loop));
    return listener;
  });

export type ForOptions = {
  /** Starts after `trigger` finishes. No timeout by default. */
  readonly timeout?: Duration;
  /** Runs once Mira is listening. Return `false` to cancel the wait. */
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
  /** For a single reply, use {@link Wait.forPacket}. */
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
  ): Effect.Effect<Listener, never, Scope.Scope> =>
    Effect.flatMap(Packets.subscribe(filter), ({ take, close }) =>
      listen(take(), handler, close()),
    ),
  /** Requires a full `%xt%zm%cmd%room%...%` packet. */
  sendToServer: (packet: `%xt%zm%${string}%`) => packets<boolean>("sendToServer", { packet }),
  /** The game treats `data` as a JSON packet from the server. */
  sendToClient: (data: { readonly cmd: string; readonly [key: string]: unknown }) =>
    packets<boolean>("sendToClient", { data }),
};

/** @group Events */
export type GameEvent =
  | { readonly type: "monsterDeath"; readonly monMapId: number }
  /** The item is awaiting pickup. */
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
  /** `""` is the map's default zone. */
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
  /** `"idle"` can mean the player respawned or left combat. */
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
      /** A monster's `monMapId` or a player's `userId`. */
      readonly targetId: number;
      readonly self: boolean;
      /** Seconds. */
      readonly duration: number | null;
      readonly icon: string | null;
    }
  | {
      readonly type: "auraRemoved";
      readonly name: string;
      readonly targetType: "monster" | "player";
      /** A monster's `monMapId` or a player's `userId`. */
      readonly targetId: number;
      readonly self: boolean;
    }
  /** A monster spoke or the server sent a message. */
  | { readonly type: "message"; readonly text: string; readonly monMapId: number | null }
  /** The item went directly into your inventory. */
  | {
      readonly type: "itemAdded";
      readonly itemId: number;
      readonly name: string;
      readonly quantity: number;
      readonly temp: boolean;
    }
  /** The server accepted a manual or scripted turn-in. */
  | { readonly type: "questCompleted"; readonly questId: number; readonly name: string };
/** @group Events */
export type EventType = GameEvent["type"];
/** @group Events */
export type EventOf<T extends EventType> = Extract<GameEvent, { readonly type: T }>;
/**
 * All specified fields must match exactly.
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

export const Events = {
  /**
   * For a single event, use {@link Wait.forEvent}.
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
   * Handles matching events one at a time in the background. Uncaught errors stop the script.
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
  ): Effect.Effect<Listener, never, Scope.Scope> =>
    Effect.flatMap(Events.subscribe(filter), ({ take, close }) => listen(take(), handler, close())),
};

export type UntilOptions = {
  /** Defaults to 100 ms. */
  readonly interval?: Duration;
  /** Waits forever when omitted. */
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
   * Checks immediately and returns `false` on timeout.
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
   * Returns `null` on timeout, disconnect, or a `false` trigger result.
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
   * Returns `null` on timeout, disconnect, or a `false` trigger result.
   * Waiting for `logout` returns the disconnect event.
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
  /** House owner. Use {@link Player.goToPlayer} to visit. */
  readonly house: string | null;
  readonly cell: string;
  readonly pad: string;
};

export type SessionStatus = {
  readonly username: string;
  /** `true` for the tab running this script. */
  readonly self: boolean;
  /** `null` while the tab is offline or outside a map. */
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
  /** Includes the current tab. */
  getAll: () => session<readonly SessionStatus[]>("all"),
  get: (username: string) => session<SessionStatus | null>("get", { username }),
  /**
   * The first `take()` returns the current status. Later calls skip intermediate changes.
   * `null` means no tab is open for this character.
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
  /**
   * Receives the current status, then the latest change since the last call.
   * Call `yield* listener.stop()` to stop watching before the script ends.
   */
  on: (
    username: string,
    handler: Handler<SessionStatus | null>,
  ): Effect.Effect<Listener, never, Scope.Scope> =>
    Effect.suspend(() => listen(watchSession(username), handler)),
};

/**
 * Paths start at the game object. Display objects and circular references throw.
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
   * A missing final key on a dynamic object or array returns `null`.
   * Missing intermediate keys, undeclared class members, and invalid Vector indices throw.
   */
  get: <A = Json>(path: string) => flash<A | null>("get", { path }),
  getStatic: <A = Json>(path: string) => flash<A | null>("getStatic", { path }),
  /** Returns `true` if any part of the path is null or missing. */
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
  /** Your player number starts at 1 and follows config order. */
  readonly number: number;
  readonly size: number;
  readonly room: number;
  readonly players: readonly string[];
};

export type ArmyStepOptions = {
  /** A timeout ends the army. Omit to wait indefinitely. */
  readonly timeout?: Duration | undefined;
};

export type ArmyUntilOptions = ArmyStepOptions & {
  /** Minimum interval between rounds. Defaults to 500 ms. */
  readonly interval?: Duration;
};

export type ArmyMapOptions = CellOptions & ArmyStepOptions;

export type ArmyUntil<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly done: Body<boolean, RunScope>;
  readonly work: Body<unknown, RunScope>;
};

export type ArmyTurns<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly players: readonly number[];
  readonly turn: Body<boolean | void, RunScope>;
};

export type Rotation = { readonly stop: () => Effect.Effect<void> };

export type LoopTauntTarget<RunScope extends Scope.Scope = Scope.Scope> = {
  readonly target: MonsterQuery;
  /** Player numbers in turn order. */
  readonly players: readonly number[];
  /**
   * Use `"focus"` to renew Focus or `{ includes }` to match a combat or server message.
   * Repeated matches within 1 second count once.
   */
  readonly on: "focus" | { readonly includes: string };
  /** Passes your turn if you return `true` or take longer than 1 second. */
  readonly skipWhen?: Body<boolean, RunScope>;
};

/**
 * Only the first group with living targets gets taunted.
 * Use each monster once per plan and each player once per group.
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

const until = <RunScope extends Scope.Scope = never>(
  label: string,
  { done, work }: ArmyUntil<RunScope>,
  { interval = "500 millis", timeout }: ArmyUntilOptions = {},
): Effect.Effect<void, never, RunScope> =>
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

/** All players must reach shared steps in the same order. */
export const Army = {
  /** Waits for all players in `~/Mira/armies/<name>.yaml`. Returns `null` on timeout. */
  start,
  /** Waits for every player to reach the same label. */
  sync,
  /** Every player receives the same list in config order. */
  gather,
  /**
   * Players keep running `work` until `done` is true for everyone.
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
  /** Uses the configured room. Everyone gets `false` if any player fails to arrive. */
  joinMap,
  /** Everyone gets `false` if any player fails to equip their set. */
  equipSet,
  /**
   * Runs in the background in player order. Return `true` if you acted.
   * Returning `false` or omitting the return value counts as a pass.
   * Call `stop()` to leave the rotation early.
   */
  takeTurns,
  /**
   * Every player must see the same targets and submit the same plan.
   * Listed players need Scroll of Enrage equipped. Leaving the map stops your rotation.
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
