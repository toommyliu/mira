---
title: Script inputs
order: 2
---

Script inputs are values a script asks you for, such as a monster name or a kill count. Mira saves what you enter in **Scripts** and passes it to every run.

## Define inputs

Export `inputs` as an object literal. Mira reads this definition and checks the values before the script runs. Pass the same definition to [`Script.inputs(inputs)`](/reference/script/#inputs) so TypeScript can infer the type of each value.

```ts
import { Script, type Inputs } from "mira";

export const inputs = {
  name: { type: "string", label: "Name", required: true, default: "Frogzard" },
  count: { type: "number", label: "Count", integer: true, min: 1, max: 100, default: 5 },
  loot: { type: "boolean", label: "Pick up drops", default: true },
  mode: { type: "select", label: "Mode", options: ["Farm", "Quest"], default: "Farm" },
  items: {
    type: "select",
    label: "Items",
    options: ["Sword", "Helm"],
    multiple: true,
    default: ["Helm"],
  },
  maps: { type: "string", label: "Maps", multiple: true, default: ["battleon", "yulgar"] },
} as const satisfies Inputs;

export default function* () {
  const values = Script.inputs(inputs);
  console.log(values.name, values.count, values.loot, values.mode, values.items, values.maps);
}
```

Keep `as const satisfies Inputs` so TypeScript checks the definition and preserves the select options. Here, `values.mode` is `"Farm" | "Quest"` and `values.items` is a read-only array of `"Sword" | "Helm"`.

## Choose input types

Every input has a `label` and an optional `description`.

Strings accept `required` and `default`. Set `multiple: true` for a list of text that you type yourself, such as monster or map names, with an array default. You add entries by pressing Return, and commas separate several at once. Blank and repeated entries are dropped, and `required` asks for at least one entry. Numbers accept `integer`, `min`, `max`, and `default`. Booleans accept `default`.

Select inputs require a nonempty `options` list. Set `multiple: true` for a list of selections and an array default. See [`Input`](/reference/script/#Input) for the types.
