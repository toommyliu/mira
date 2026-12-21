import type { Effect } from "effect/Effect";
import type { Equals } from "effect/Types";

import {
  Drops,
  Player,
  Quests,
  Settings,
  type BoostConfig,
  type DropConfig,
  type GameSettings,
  type ItemQuery,
  type QuestConfig,
  type QuestRegistration,
  type SettingsPatch,
  type TemporaryOptions,
} from "../src/mira.ts";

type Expect<T extends true> = T;
type Edit<A, R> = (value: A, options?: TemporaryOptions) => Effect<R>;

export type Signatures = [
  Expect<Equals<TemporaryOptions, { readonly temporary?: boolean }>>,
  Expect<Equals<typeof Settings.update, Edit<SettingsPatch, GameSettings>>>,
  Expect<Equals<typeof Drops.register, Edit<readonly ItemQuery[], void>>>,
  Expect<Equals<typeof Drops.configure, Edit<Partial<DropConfig>, DropConfig>>>,
  Expect<Equals<typeof Quests.register, Edit<readonly QuestRegistration[], void>>>,
  Expect<Equals<typeof Quests.configure, Edit<Partial<QuestConfig>, QuestConfig>>>,
  Expect<Equals<typeof Player.boosts.register, Edit<readonly ItemQuery[], void>>>,
  Expect<Equals<typeof Player.boosts.configure, Edit<Partial<BoostConfig>, BoostConfig>>>,
];

export function* restore() {
  yield* Settings.update(yield* Settings.get());
  yield* Quests.register(yield* Quests.getRegistered());
}

export function* configure() {
  const options: TemporaryOptions = { temporary: true };
  yield* Settings.update({ rendering: "minimal", customName: null }, options);
  yield* Drops.register(["Gem", { itemId: 3 }], options);
  yield* Drops.configure({ rejectOthers: true }, {});
  yield* Quests.register([609, { questId: 2857, rewardItemId: 42 }], options);
  yield* Quests.configure({ acceptRequirements: true });
  yield* Player.boosts.register(["XP Boost"], { temporary: false });
  yield* Player.boosts.configure({ enabled: true }, options);

  // @ts-expect-error a quest choice needs a quest ID
  yield* Quests.register([{ rewardItemId: 42 }], options);
  // @ts-expect-error item IDs need an itemId selector
  yield* Drops.register([3], options);
  // @ts-expect-error script options are saved separately
  yield* Settings.update({ safeStartStop: true }, options);
  // @ts-expect-error temporary belongs in the options argument
  yield* Drops.configure({ rejectOthers: true, temporary: true });
  // @ts-expect-error unregister always removes the entry from the session
  yield* Player.boosts.unregister(["XP Boost"], options);
}
