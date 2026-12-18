---
title: Script inputs
order: 2
---

Set values in **Scripts** without editing the script. Mira saves your last valid values and checks them before each run.

## Define inputs

Export `inputs` as an object literal. Pass it to [`Script.inputs`](/reference/script/#inputs) without `yield*`.

```ts
import { Combat, Script, type Inputs } from "mira";

export const inputs = {
  monster: { type: "string", label: "Monster", required: true, default: "Frogzard" },
  count: { type: "number", label: "Kills", integer: true, min: 1, default: 5 },
  mode: { type: "select", label: "Search", options: ["Cell", "Map"], default: "Cell" },
} as const satisfies Inputs;

export default function* () {
  const { monster, count, mode } = Script.inputs(inputs);
  for (let i = 0; i < count; i++) {
    if (mode === "Map" && !(yield* Combat.hunt(monster))) return;
    if (!(yield* Combat.kill(monster))) return;
  }
}
```

`as const satisfies Inputs` checks the definition and keeps `mode` typed as `"Cell" | "Map"`.

## Choose input types

Each [input](/reference/script/#Input) needs a `label`. All types accept `description` and `default`.

| Type      | Options                                           |
| --------- | ------------------------------------------------- |
| `string`  | Set `required: true` to reject blank text.        |
| `number`  | Restrict values with `integer`, `min`, and `max`. |
| `boolean` | Defaults to `false`.                              |
| `select`  | Provide at least one choice in `options`.         |

For a list, set `multiple: true` on a `string` or `select` input. Use an array for its default.

In a text list, press Return or separate entries with commas. Mira skips blanks and duplicates. A required list needs at least one entry.

## Presets

A preset is a named set of saved input values for a script. Select **Save as preset** in the script header to create one. Changes you make after you load a preset apply to your next run without modifying the saved preset.

In **Manager**, select a named preset instead of **Current inputs** to keep a setup separate from later edits. Preset updates apply to future runs, not jobs already queued or running.
