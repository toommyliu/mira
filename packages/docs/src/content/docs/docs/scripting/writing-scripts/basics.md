---
title: Basics
order: 1
---

A Mira script is a TypeScript or JavaScript module whose default export is a generator function controlling a single game tab. Save this example as `~/Mira/scripts/map.ts`:

```ts
import { Player } from "mira";

export default function* () {
  const map = yield* Player.getMap();
  console.log(map);
}
```

Use `yield*` to wait for game calls and get their results. Synchronous helpers like [`Script.inputs`](/reference/script/#inputs) return directly without `yield*`.

## Run the script

Log in, open **Scripts**, select `map.ts`, and click **Run** (or **Add to queue** to run it after the current script finishes). Mira picks up `.ts`, `.mts`, `.js`, and `.mjs` files in your script folders, and prints `console` output and errors in the **Log** view for the selected tab.

## Set up your editor

Mira writes a `tsconfig.json` into each script folder and installed package so editors get autocomplete and type checking automatically. If a folder already has a `tsconfig.json`, Mira won't overwrite it; add `extends` manually (replacing `you` with your macOS username):

```json
{
  "extends": "/Users/you/Library/Application Support/Mira/types/tsconfig.json"
}
```

## Name the script

Export a `meta` object with string literals to set a display name and description in **Scripts**:

```ts
import type { Meta } from "mira";

export const meta = {
  name: "Current map",
  description: "Prints the current map name in the log.",
} satisfies Meta;
```

## Next steps

- [Browse the API reference](/reference/)
- [Add configurable inputs](/docs/scripting/inputs/)
- [Share scripts in a package](/docs/scripting/packages/)
- [Run Skua C# scripts](/docs/scripting/skua/setup/)
- [Read about cleanup, globals, and runtime limits](/docs/scripting/writing-scripts/advanced/)
