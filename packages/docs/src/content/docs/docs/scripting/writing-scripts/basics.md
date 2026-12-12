---
title: Basics
order: 1
---

A Mira script controls one game tab. Save this example as `~/Mira/scripts/map.ts`.

```ts
import { Player } from "mira";

export default function* () {
  const map = yield* Player.getMap();
  console.log(map);
}
```

Export a generator function as the default. Use `yield*` to wait for a call and get its result. Synchronous calls like [`Script.inputs`](/reference/script/#inputs) return directly.

## Run the script

Log in, open **Scripts**, select `map.ts`, and click **Run**. Use **Add to queue** to run it later.

Mira lists ES modules with the extensions `.ts`, `.mts`, `.js`, and `.mjs`.

## Read script output

Open **Log** in **Scripts** to see the map name. The log shows output, errors, and run times for the selected tab.

## Show progress while a script runs

Use [`Script.status`](/reference/script/#status) to show what a script is doing without adding lines to the log.

```ts
import { Combat, Player, Script } from "mira";

export default function* () {
  yield* Script.status("Joining Battleunder B");
  if (!(yield* Player.joinMap("battleunderb"))) return;
  yield* Script.status("Collecting 50 Bone Dust");
  yield* Combat.farm("Skeleton Warrior", { name: "Bone Dust", quantity: 50 });
}
```

Each call replaces the current line. Mira displays up to 96 characters, so put important information first. Anyone viewing the paired dashboard can read this text. The line clears when the run ends. To clear it earlier, use `yield* Script.status(null)`.

## Set up your editor

Mira adds a `tsconfig.json` to each script folder and installed package. Open the folder in your editor for autocomplete and type checking.

If you already have a `tsconfig.json`, Mira leaves it alone. Add this setting and replace `you` with your macOS username.

```json
{
  "extends": "/Users/you/Library/Application Support/Mira/types/tsconfig.json"
}
```

## Name the script

Export `meta` to replace the file name in Mira and add a description in **Scripts**. Both values must be string literals.

```ts
import type { Meta } from "mira";

export const meta = {
  name: "Current map",
  description: "Prints the current map name in the log.",
} satisfies Meta;
```

## Next steps

- [Look up a call](/reference/).
- [Add inputs](/docs/scripting/inputs/).
- [Share scripts in a package](/docs/scripting/packages/).
- [Run Skua scripts](/docs/scripting/skua/setup/).
- [Check runtime limits and cleanup rules](/docs/scripting/writing-scripts/advanced/).
