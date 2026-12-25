import { callDomain, callHttp, type Args } from "../src/call.ts";
import type * as Sdk from "../src/mira.ts";
import type { eventFields } from "../src/wire.generated.ts";

type Check<T extends never> = T;
type Extra<Options, Args, Tag extends keyof Options & keyof Args = never> = Options extends unknown
  ? Exclude<keyof Options, keyof Extract<Args, Pick<Options, Tag>>>
  : never;

type Profile = Exclude<Args<"combat", "kill">["profile"], string | null | undefined>;
type QuestLoad = "get" | "loadBatch" | "accept" | "acceptBatch" | "history" | "fakeComplete";

export type SpreadKeys = [
  Check<Extra<Sdk.CellOptions, Args<"player", "joinMap">>>,
  Check<Extra<Sdk.CellOptions, Args<"world", "setSpawnPoint">>>,
  Check<Extra<Sdk.PadOptions, Args<"player", "jumpToCell">>>,
  Check<Extra<Sdk.WalkOptions, Args<"player", "walkTo">>>,
  Check<Extra<Sdk.RestOptions, Args<"player", "rest">>>,
  Check<Extra<Sdk.OutfitOptions, Args<"player", "wearOutfit" | "equipOutfit">>>,
  Check<Extra<Sdk.MonsterOptions, Args<"world", "monsters">>>,
  Check<Extra<Sdk.SkillOptions, Args<"combat", "useSkill">>>,
  Check<Extra<Sdk.HuntOptions, Args<"combat", "hunt">>>,
  Check<Exclude<Extra<Sdk.KillOptions, Args<"combat", "kill">>, "skillInterval">>,
  Check<Exclude<Extra<Sdk.FarmOptions, Args<"combat", "farm">>, "skillInterval">>,
  Check<Extra<Sdk.Profile, Profile>>,
  Check<Extra<Sdk.Trigger, NonNullable<Profile["triggers"]>[number]>>,
  Check<Exclude<Extra<Sdk.ArmyMapOptions, Args<"player", "joinMap">>, "timeout">>,
  Check<Extra<Sdk.PriorityStep, NonNullable<Profile["priority"]>[number]>>,
  Check<Extra<Sdk.Step, Profile["steps"][number]>>,
  Check<Extra<Sdk.Condition, NonNullable<Profile["steps"][number]["when"]>[number], "type">>,
  Check<Extra<Sdk.QuestLoadOptions, Args<"quests", QuestLoad>>>,
  Check<Extra<Sdk.CompleteOptions, Args<"quests", "complete">>>,
  Check<
    Extra<
      Exclude<Sdk.QuestRegistration, number>,
      Args<"questRegistry", "register">["quests"][number]
    >
  >,
  Check<Extra<Sdk.QuestConfig, Args<"questRegistry", "configure">>>,
  Check<Extra<Sdk.DropConfig, Args<"dropRegistry", "configure">>>,
  Check<Extra<Sdk.BoostConfig, Args<"boostRegistry", "configure">>>,
  Check<Extra<Sdk.QuantityOptions, Args<"shops", "canBuy" | "buy" | "sell">>>,
  Check<Extra<Sdk.EnhancementSelector, Args<"shops", "enhanceItem">>>,
  Check<Extra<Sdk.EquipEnhancementSelector, Args<"inventory", "equipByEnhancement">>>,
  Check<Extra<Sdk.EquipOptions, Args<"inventory", "equip" | "equipByEnhancement">>>,
  Check<Extra<Sdk.SettingsPatch, Args<"settings", "update">>>,
  Check<Extra<Sdk.AutoReloginSettings, Args<"autoRelogin", "update">>>,
  Check<Extra<Sdk.ScriptOptionsPatch, Args<"scriptOptions", "update">>>,
  Check<Extra<Sdk.Rooms, NonNullable<Args<"scriptOptions", "update">["rooms"]>, "kind">>,
  Check<Extra<Sdk.WatchdogRule, NonNullable<Args<"scriptOptions", "update">["stalled" | "every"]>>>,
];

type Difference<A, B> = Exclude<A, B> | Exclude<B, A>;
type EventScalars = { string: string; boolean: boolean; integer: number; number: number };
type FieldValue<F> = F extends readonly string[]
  ? F[number]
  : F extends keyof EventScalars
    ? EventScalars[F]
    : F extends `${infer Inner extends keyof EventScalars}?`
      ? EventScalars[Inner] | null
      : never;
type EventFields = typeof eventFields;
type EventRow = {
  [K in keyof EventFields]: { type: K } & {
    [F in keyof EventFields[K]]: FieldValue<EventFields[K][F]>;
  };
}[keyof EventFields];

export type Queries = [
  Check<Difference<Sdk.GameEvent, EventRow>>,
  Check<Difference<Sdk.Skill, Args<"combat", "useSkill">["skill"]>>,
  Check<Difference<Sdk.ItemQuery, Args<"inventory", "item">["query"]>>,
  Check<Difference<Sdk.InventoryPool, NonNullable<Args<"inventory", "usedSlots">["pool"]>>>,
  Check<
    Difference<Sdk.EnhancementSlot, NonNullable<Args<"inventory", "equipByEnhancement">["slot"]>>
  >,
  Check<Difference<Sdk.MonsterQuery, Args<"world", "monster">["query"]>>,
  Check<Difference<Sdk.FactionQuery, Args<"player", "faction">["query"]>>,
  Check<Difference<Sdk.ShopItemQuery, Args<"shops", "item">["query"]>>,
];

export const privateRooms = callDomain("scriptOptions")("update", { rooms: { kind: "private" } });

export const rejected = [
  // @ts-expect-error the native packet map accepts only JSON values
  callDomain("packets")("sendToClient", { data: { cmd: "test", value: Symbol() } }),
  // @ts-expect-error only deserializable ScriptRequest domains are callable
  callDomain("skua"),
  // @ts-expect-error Flash operations are checked like every other domain
  callDomain("flash")("invalid", { path: "example" }),
  // @ts-expect-error writes require text
  callDomain("fs")("write", { path: "log.txt" }),
  // @ts-expect-error the temporary flag defaults to false and cannot be null
  callDomain("dropRegistry")("configure", { temporary: null }),
  // @ts-expect-error only quest configuration accepts acceptRewards
  callDomain("boostRegistry")("configure", { acceptRewards: true }),
  // @ts-expect-error durations must already be converted to milliseconds
  callDomain("combat")("kill", {
    query: "Frogzard",
    profile: { onCooldown: "wait", steps: [{ skill: 1, pauseAfter: "1 second" }] },
  }),
  // @ts-expect-error HTTP requests have no operation tag
  callHttp({ domain: "http", op: "get", url: "https://example.com" }),
];
