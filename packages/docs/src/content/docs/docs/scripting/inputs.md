---
title: Script inputs
order: 2
---

Inputs let you configure a script from the **Scripts** window without editing code. Mira validates values before starting and remembers your last valid configuration.

## Define inputs

Export `inputs` as an object literal and read the values synchronously with [`Script.inputs`](/reference/script/#inputs):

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

Using `as const satisfies Inputs` validates the schema and preserves literal types like `"Cell" | "Map"`.

## Input types

Every [input](/reference/script/#Input) requires a `label`, and all types accept optional `description` and `default` fields:

| Type      | Options                                            |
| --------- | -------------------------------------------------- |
| `string`  | Set `required: true` to disallow blank values.     |
| `number`  | Constrain values with `integer`, `min`, and `max`. |
| `boolean` | Defaults to `false`.                               |
| `select`  | Provide at least one choice in `options`.          |

Add `multiple: true` on `string` or `select` inputs (with an array `default`) to accept a list of values. In a text list, separate entries with Return or commas; blanks and duplicates are ignored.

## Presets

Click **Save as preset** in the script header to save named configurations you can reuse later or assign to [setups](/docs/app/manager/#setups) in **Manager** independently of your current form values.
