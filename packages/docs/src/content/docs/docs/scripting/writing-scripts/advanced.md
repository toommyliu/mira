---
title: Advanced
description: Script cleanup, available APIs, and runtime limits.
order: 4
---

## Every run starts fresh

Globals, module state, timers, listeners, and subscriptions end with the run.

## Configure one run

Pass `{ temporary: true }` as the last argument to [`Settings.update`](/reference/settings/#update) or to `register` and `configure` on [`Drops`](/reference/drops/#register), [`Quests`](/reference/quests/#register), and [`Player.boosts`](/reference/player/#boosts.register). Mira undoes these changes when the run ends, even on an error or a forced stop. You don't need a `finally` block.

```ts
import { Combat, Drops, Player, Quests, Script, Settings } from "mira";

export default function* () {
  const temporary = { temporary: true };
  yield* Settings.update({ skipCutscenes: true }, temporary);
  yield* Drops.register(["Tainted Gem", "Dark Crystal Shard"], temporary);
  yield* Quests.configure({ acceptRequirements: true }, temporary);
  yield* Quests.register([609, 2857], temporary);
  yield* Drops.configure({ rejectOthers: true }, temporary);
  yield* Player.boosts.register(["Gold Boost"], temporary);

  while (!Script.signal.aborted) {
    if (!(yield* Combat.kill("Tainted Elemental"))) return;
  }
}
```

`Settings.update` and `configure` change only the fields you pass. They return the settings or configuration now in effect, including temporary changes.

`register` returns `void` and adds to existing registrations. For example, `yield* Drops.register(["Unidentified 13"], { temporary: true })` keeps both drops above and any already registered in the session.

For drops and boosts, registering an item by both ID and name creates two entries. Mira ignores case and surrounding spaces when checking for duplicate names, so `"Tainted Gem"` and `" tainted gem "` count as one entry.

For the same quest ID, the latest registration wins. Pass `{ questId, rewardItemId }` to choose a reward or just the quest ID to clear a previous choice for this run.

## Some changes outlast the run

If you omit `temporary` or set it to `false`, Mira leaves game settings in place when the run ends. Drop, quest, and boost registrations and configuration last until the session closes.

Edits you make in the app or without `temporary: true` take effect immediately and survive cleanup, even if they replace a temporary change. For example, `yield* Drops.configure({ rejectOthers: false })` turns off automatic rejection for the session. The temporary registrations still end with the run.

[`Script.options.update`](/reference/script/#options.update) saves the options in the **Scripts** window for the logged-in character.

## Clean up on stop

Stopping a script or calling [`Script.exit`](/reference/script/#exit) aborts [`Script.signal`](/reference/script/#signal) before cleanup. Neither goes through `catch`.

On stop or exit, Mira stops army rotations and waits for the current follow move to finish before the main generator enters `finally`. You can't start a new rotation or follow during cleanup.

On stop, `finally` blocks and Effect finalizers have up to 5 seconds to finish. Time spent waiting for a follow move, including a server switch already in progress, is counted separately. If JavaScript is still executing when you stop the script, Mira can skip cleanup.

## Available globals

- The `console` methods `log`, `debug`, `info`, `warn`, and `error` write to **Log**.
- `setTimeout`, `setInterval`, `clearTimeout`, and `clearInterval`
- `performance.now()` returns milliseconds since the run started.
- `AbortController` and `AbortSignal`
- `TextEncoder` and `TextDecoder` (UTF-8 only)
- `atob`, `btoa`, and `queueMicrotask`

## Missing APIs

Scripts have no DOM, browser storage, `fetch`, `XMLHttpRequest`, `WebSocket`, `URL`, `URLSearchParams`, `crypto`, or `structuredClone`. Without `Intl`, `toLocaleString()` ignores the locale.

Node globals, built-in modules, and npm packages are unavailable. Use [`mira/fs`](/reference/fs/) for files and [`mira/http`](/reference/http/) for requests.

## TypeScript syntax

Mira skips type checking. [Set up your editor](/docs/scripting/writing-scripts/basics/#set-up-your-editor) to catch errors.

Use `import type` for types. Replace `enum` and `const enum` with `as const` objects.

```ts
const Mode = { Hunt: "hunt", Rest: "rest" } as const;
type Mode = (typeof Mode)[keyof typeof Mode];
```

## Use Effect

Mira includes [Effect](https://effect.website/docs) 4.1.2. You can import `effect` and top-level modules like `effect/Schedule`. Nested paths like `effect/http/HttpClient` are unavailable.

## Limits

Mira stops a script after 5 seconds without a wait. In long computations, yield periodically with `yield* Script.sleep(1)`.

Each run has 64 MiB of memory and a 1 MiB call stack.
