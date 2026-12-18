---
title: Loop taunting
order: 9
---

[`Army.loopTaunt`](/reference/army/#loopTaunt) rotates Scroll of Enrage casts across army members to keep monsters taunted.

## Start a rotation

Equip Scroll of Enrage on each taunter and have every [army member](/docs/scripting/army/coordinate/) call [`Army.loopTaunt`](/reference/army/#loopTaunt) with the same plan from a cell where all targets are visible:

```ts
import { Army, Combat } from "mira";

export default function* () {
  yield* Army.start("example");
  const rotation = yield* Army.loopTaunt([[{ target: "Boss", players: [1, 2], on: "focus" }]]);
  yield* Combat.kill("Boss");
  yield* rotation.stop();
}
```

The rotation stops automatically if you leave the map or the script ends.

## Targets and triggers

A plan is a priority list of groups, and the army taunts whichever group first has living targets. Each monster can appear once per plan, and each player once per group. In this four-player setup, two pairs renew Focus on the adds until both die, then everyone rotates on the boss's telegraph:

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

Message triggers (`{ includes }`) match combat and server text regardless of case or extra whitespace. To skip a turn conditionally, add `skipWhen` (for example `skipWhen: () => Player.hasAura("Stunned")`); dead, moving, or on-cooldown players are skipped automatically.
