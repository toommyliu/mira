---
title: Loop taunting
order: 9
---

Players take turns casting Scroll of Enrage to keep a monster taunted.

## Start a rotation

Equip the scroll on each taunter. Every [army member](/docs/scripting/army/coordinate/) must see the same targets and call [`Army.loopTaunt`](/reference/army/#loopTaunt) with the same plan.

```ts
import { Army, Combat } from "mira";

export default function* () {
  yield* Army.start("example");
  const rotation = yield* Army.loopTaunt([[{ target: "Boss", players: [1, 2], on: "focus" }]]);
  yield* Combat.kill("Boss");
  yield* rotation.stop();
}
```

Leaving the map or ending the script also stops the rotation.

## Choose targets and triggers

Each inner list is a group. The army taunts the first group with living targets. Use each monster once per plan and each player once per group.

In this four-player plan, two pairs taunt the adds as Focus wears off. When both adds die, everyone takes turns on the boss.

```ts
import type { LoopTauntPlan } from "mira";

const plan: LoopTauntPlan = [
  [
    { target: { monMapId: 2 }, players: [1, 2], on: "focus" },
    { target: { monMapId: 3 }, players: [3, 4], on: "focus" },
  ],
  [{ target: "Boss", players: [1, 2, 3, 4], on: { includes: "prepares" } }],
];
```

`includes` matches combat and server messages, ignoring case and extra spaces. Repeats within 1 second count once.

Use `skipWhen` to pass a turn, for example `skipWhen: () => Player.hasAura("Stunned")`. Players who are dead, moving, or on cooldown pass automatically.
