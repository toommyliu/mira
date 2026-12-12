import { Script, type ScriptConfig } from "../src/mira.ts";

const farm = {
  settings: { rendering: "minimal", customName: null },
  drops: { register: ["Gem", { itemId: 3 }], rejectOthers: true },
  quests: { register: [609, { questId: 2857, rewardItemId: 42 }], acceptRequirements: true },
  boosts: { register: ["XP Boost"], enabled: true },
} as const satisfies ScriptConfig;

export function* configure() {
  const result: void = yield* Script.configure(farm);
  yield* Script.configure({ quests: { acceptRewards: false } });
  yield* Script.configure({});
  return result;
}

export const rejected: readonly ScriptConfig[] = [
  // @ts-expect-error a quest choice needs a quest ID
  { quests: { register: [{ rewardItemId: 42 }] } },
  // @ts-expect-error item IDs need an itemId selector
  { drops: { register: [3] } },
  // @ts-expect-error script options are saved separately
  { settings: { safeStartStop: true } },
];
