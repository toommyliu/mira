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

Show progress in Mira and on paired dashboards with [`yield* Script.status("18/50 Bone Dust")`](/reference/script/#status). Pass `null` to clear it.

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
