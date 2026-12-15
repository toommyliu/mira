---
title: Script inputs
order: 2
---

Set values in **Scripts** without editing the script. Mira saves the last valid values even if you close the window without running the script. It checks the inputs before each run.

## Save and reuse inputs

Choose **Save as preset** in the script header to save all its input values together. Preset names can be up to 32 characters long. Point at a preset or move to it with the arrow keys to preview the values. Select it to load them.

For example, save a farming goal of 500 as **Daily restock**, then change the goal to 750. **Edited** appears next to the preset name. Running from Scripts uses 750. The preset still holds 500.

- **Update preset** saves 750 to Daily restock.
- **Revert changes** puts 500 back in the form.
- **Save as new** keeps both versions under separate names.

## Use presets in a setup

In **Manager**, edit a setup and choose a default script and preset. Each account uses the default until you choose a script or preset on its card. Choose **Use default** in the card’s script menu to restore both defaults.

**Current inputs** uses whatever values the script has when the setup starts. Choose a named preset to keep a scheduled run independent of one-off edits. Updating that preset affects future starts. Jobs already queued or running keep their inputs.

## Run from the web dashboard

The [web dashboard](/docs/app/remote-access/) uses the current values in **Scripts**, or each input's `default`.

## Upgrading

Mira shortens existing preset names longer than 32 characters and adds a number if two names would match. The next time you save inputs for that script, Mira saves the shorter names. Your setups keep using the same presets.

Mira imports older saved inputs into `~/Mira/inputs/` once and leaves the original `script-inputs.json` untouched. Existing setups keep using current inputs until you choose a preset or assign a different script to an account.

Older versions of Mira can't read setups with presets or per-account assignments. Before saving the first such setup, Mira backs up your accounts in `~/Library/Application Support/Mira/accounts.before-presets.json`. To downgrade, quit Mira, keep a copy of your latest `accounts.json`, and restore the backup as `accounts.json`. The backup predates any later account or setup changes.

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
