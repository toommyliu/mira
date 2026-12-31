---
title: Army scripts
order: 8
---

An army coordinates several accounts running the same script so they can join one room, synchronize progress, and take turns using [`Army`](/reference/army/).

## Create an army config

Save a YAML config under `~/Mira/armies/` (for example `~/Mira/armies/example.yaml`), quoting the room number so YAML keeps it as a string. Accounts are numbered starting at 1 in the order they appear in `players`:

```yaml
players:
  - FirstPlayer
  - SecondPlayer
room: "1234"
items:
  tank: Legion Revenant
sets:
  battle:
    default:
      class: tank
    player2:
      class: Lord of Order
```

`items` defines reusable item aliases, and each set under `sets` can specify `default` gear plus per-player overrides (`player1`, `player2`, etc.). Supported fields are `safeClass`, `safePot`, `class`, `weapon`, `cape`, `helm`, `armor`, `pet`, `pots` (a list), and `scroll`. When [`Army.equipSet`](/reference/army/#equipSet) runs, it swaps through `safeClass` and `safePot` before switching to `class` and gear, consumes `pots` in order, and equips `scroll` last so drinking potions doesn't overwrite the consumable slot.

## Start the army

Run the script on each account (individually or as a [setup](/docs/app/manager/#setups) in **Manager**), passing the config filename without `.yaml`:

```ts
import { Army } from "mira";

export default function* () {
  const army = yield* Army.start("example", { timeout: "1 minute" });
  if (!army) return;
  console.log(`Player ${army.number} of ${army.size}`);
  if (!(yield* Army.joinMap("battleontown"))) return;
  yield* Army.equipSet("battle");
}
```

## Sync and gather

Every player must reach shared steps in the same order. [`Army.sync`](/reference/army/#sync) holds everyone at a named label until the whole group arrives, and [`Army.gather`](/reference/army/#gather) also exchanges a value from each player in config order:

```ts
import { Army, Inventory } from "mira";

export default function* () {
  yield* Army.start("example");
  const count = yield* Inventory.getQuantity("Healer Elixir");
  const counts = yield* Army.gather("potions", count);
  if (counts.some((n) => n < 5)) return;
  yield* Army.joinMap("arcangrove");
}
```

Shared steps wait indefinitely unless you pass a `timeout`, which returns `null` on `start` and ends the army on any later step.

## Work until everyone is done

[`Army.until`](/reference/army/#until) keeps running `work` (defaulting to a 500 ms minimum `interval` between rounds) until `done` returns `true` for every player:

```ts
import { Army, Combat } from "mira";

export default function* () {
  yield* Army.start("example");
  if (!(yield* Army.joinMap("arcangrove", { cell: "LeftBack" }))) return;

  let kills = 0;
  yield* Army.until("three kills each", {
    done: function* () {
      return kills >= 3;
    },
    work: function* () {
      if (yield* Combat.kill("Gorillaphant")) kills++;
    },
  });
}
```

## Take turns

[`Army.takeTurns`](/reference/army/#takeTurns) starts a background rotation once all listed players join the same label. Have `turn` return `true` when you act, or return `false` or nothing to pass your turn:

```ts
import { Army, Combat } from "mira";

export default function* () {
  yield* Army.start("example");
  const rotation = yield* Army.takeTurns("skill 3", {
    players: [1, 2],
    turn: () => Combat.useSkill(3, { target: "Boss" }),
  });
  yield* Combat.kill("Boss", { skills: [1, 2, 4] });
  yield* rotation.stop();
}
```
