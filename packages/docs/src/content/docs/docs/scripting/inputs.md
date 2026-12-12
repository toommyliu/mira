---
title: Script inputs
order: 2
---

Script inputs are values a script asks you for, such as a monster name or a kill count. Mira remembers the last valid values you enter in **Scripts**, even if you close the window without running the script.

## Save and reuse inputs

Choose **Save as preset** in the script header to save all its input values together. Point at a preset or move to it with the arrow keys to preview the values. Select it to load them.

For example, save a farming goal of 500 as **Daily restock**, then change the goal to 750. **Edited** appears next to the preset name. Running from Scripts uses 750. The preset still holds 500.

- **Update preset** saves 750 to Daily restock.
- **Revert changes** puts 500 back in the form.
- **Save as new** keeps both versions under separate names.

## Use presets in a setup

In **Manager**, edit a setup and choose a default script and preset. Each account uses the default until you choose a script or preset on its card. Choose **Use default** in the card’s script menu to restore both defaults.

**Current inputs** uses whatever values the script has when the setup starts. Choose a named preset to keep a scheduled run independent of one-off edits. Updating that preset affects future starts. Jobs already queued or running keep their inputs.

## Upgrading

Mira imports older saved inputs into `~/Mira/inputs/` once and leaves the original `script-inputs.json` untouched. Existing setups keep using current inputs until you choose a preset or assign a different script to an account.

Older versions of Mira can't read setups with presets or per-account assignments. Before saving the first such setup, Mira backs up your accounts in `~/Library/Application Support/Mira/accounts.before-presets.json`. To downgrade, quit Mira, keep a copy of your latest `accounts.json`, and restore the backup as `accounts.json`. The backup predates any later account or setup changes.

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
