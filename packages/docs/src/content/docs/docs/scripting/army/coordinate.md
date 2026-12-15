---
title: Army scripts
order: 8
---

An army runs the same script on several accounts. Use [`Army`](/reference/army/) to meet in one room, share progress, and take turns.

## Create an army config

Save `~/Mira/armies/example.yaml`. Replace the player names and quote the room number. Player numbers start at 1 in list order.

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

## Define gear sets

`items` defines aliases. In the `battle` set, player 1 uses `tank` (Legion Revenant). Player 2 overrides just the class with Lord of Order.

Set gear under `default` or `playerN`. Use `class`, `weapon`, `cape`, `helm`, `armor`, `pet`, `scroll`, `safeClass`, `safePot`, or `pots`. Only `pots` takes a list.

## Start the army

Run the script on every account, individually or through **Manager**. Pass the config name without `.yaml`.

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

All players must reach shared steps in the same order. [`Army.sync`](/reference/army/#sync) waits at a label. [`Army.gather`](/reference/army/#gather) also shares each player's value in config order.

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

Steps wait indefinitely by default. A timeout on `start` returns `null`. A timeout on a shared step ends the army.

## Coordinate work in rounds

[`Army.until`](/reference/army/#until) keeps everyone working until all players meet the goal. Faster players may get more than three kills here.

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

Set `interval` to change the minimum time between rounds. The default is 500 ms.

## Take turns

[`Army.takeTurns`](/reference/army/#takeTurns) starts when all listed players join the same rotation. Return `true` after acting. Returning `false` or omitting the return value counts as a pass. If everyone passes, the next round waits 1 second.

Reserve skill 3 for the rotation by leaving it out of `Combat.kill`.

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
