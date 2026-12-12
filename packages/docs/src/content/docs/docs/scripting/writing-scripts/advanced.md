---
title: Advanced
order: 4
---

Mira runs each script in its own [QuickJS](https://quickjs-ng.github.io/quickjs/) engine, not in Node or a browser. That affects what a run keeps, which APIs a script can use, and when Mira stops a script.

## Use Effect

The script runtime is built on [Effect](https://effect.website/docs). Mira bundles `effect` 4.1.2, so scripts can import it directly. Top-level modules such as `effect/Schedule` work, but nested ones such as `effect/http/HttpClient` don't.

## Every run starts fresh

Mira creates a new engine for each run and discards it when the run ends. Globals, module state, timers, and listeners don't carry over, so you don't need to clear them. Packet and event subscriptions also close with the run.

## Configure one run

Use [`Script.configure`](/reference/script/#configure) for settings and registrations that should last only for this run. Mira removes them even on a forced stop, so you don't need a `finally` block.

```ts
import { Combat, Script } from "mira";

export default function* () {
  yield* Script.configure({
    settings: { skipCutscenes: true },
    drops: { register: ["Tainted Gem", "Dark Crystal Shard"], rejectOthers: true },
    quests: { register: [609, 2857], acceptRequirements: true },
    boosts: { register: ["Gold Boost"] },
  });

  while (!Script.signal.aborted) {
    if (!(yield* Combat.kill("Tainted Elemental"))) return;
  }
}
```

Each call overrides only the fields you pass. A helper can add a drop without changing the quests or settings above. `yield* Script.configure({})` leaves everything as it is.

Registrations combine with those already in the session and those from earlier calls. For drops and boosts, an item's ID and name are separate keys. Registering both creates two entries. Mira ignores case and surrounding spaces when checking for duplicate names, so `"Tainted Gem"` and `" tainted gem "` count as one entry.

For the same quest ID, the latest registration wins. Pass `{ questId, rewardItemId }` to choose a reward or just the quest ID to clear a previous choice for this run.

## Some changes outlast the run

Mira keeps changes you make in the app or through these calls, even if `Script.configure` temporarily overrides them.

- [`Settings.update`](/reference/settings/#update) changes game settings beyond the current run.
- `register` and `configure` on [`Drops`](/reference/drops/#register), [`Quests`](/reference/quests/#register), and [`Player.boosts`](/reference/player/#boosts.register) apply until the session closes.
- [`Script.options.update`](/reference/script/#options.update) saves the options in the **Scripts** window for the logged-in character.

When one of these calls changes a field or registration set by `Script.configure`, the new value takes effect immediately and stays in place after the run ends. For example, calling `yield* Drops.configure({ rejectOthers: false })` after the setup above turns off automatic rejection for the session. The two drop registrations still end with the run.

## Clean up on stop

When you stop a script, Mira aborts [`Script.signal`](/reference/script/#signal), then runs `finally` blocks and Effect finalizers. `catch` blocks catch errors from calls and your own code, but not a stop or [`Script.exit`](/reference/script/#exit). Cleanup can still make calls and wait. Mira ends the run if cleanup takes more than 5 seconds.

If the script is in the middle of running code when you stop it, Mira ends it right away and skips the script's cleanup.

## Available globals

Mira adds these globals:

- `console.log`, `console.debug`, `console.info`, `console.warn`, and `console.error`, which write to the **Log** page.
- `setTimeout`, `setInterval`, `clearTimeout`, and `clearInterval`.
- `performance.now()`, which returns the milliseconds since the run started.
- `AbortController` and `AbortSignal`.
- `TextEncoder` and `TextDecoder`, for UTF-8 only.

QuickJS adds `atob`, `btoa`, and `queueMicrotask` to standard JavaScript.

## Missing APIs

Scripts don't have these:

- `fetch`, `XMLHttpRequest`, and `WebSocket`. Use [`mira/http`](/reference/http/) for HTTP requests.
- `Intl`. `toLocaleString` ignores the locale, so `(1234567.5).toLocaleString()` returns `"1234567.5"`.
- `structuredClone`, `URL`, `URLSearchParams`, and `crypto`. Use `Math.random` for random numbers.
- Node's `require`, `process`, `Buffer`, and built-in modules such as `fs`. Use [`mira/fs`](/reference/fs/) for files.
- `window`, `document`, `localStorage`, and the rest of the DOM.

Scripts can't import from npm. They can import [`mira`](/reference/), [`mira/fs`](/reference/fs/), [`mira/http`](/reference/http/), [`mira/schema`](/reference/schema/), `effect` and its top-level modules, [installed packages](/docs/scripting/packages/), and files in their own folder.

## TypeScript syntax

Mira runs scripts without type-checking. [Set up your editor](/docs/scripting/writing-scripts/basics/#set-up-your-editor) to catch type errors as you write. Use `import type` for type-only imports.

Use syntax Mira can erase, such as type annotations and interfaces. Declaring an `enum` or `const enum` can cause load errors or incorrect values. Use an `as const` object for named values.

```ts
const Mode = { Hunt: "hunt", Rest: "rest" } as const;
type Mode = (typeof Mode)[keyof typeof Mode];
```

## Limits

Mira stops a script that goes 5 seconds without waiting on a `yield*`. A loop that only computes never waits, so add a `yield* Script.sleep("1 millis")` inside it.

Mira stops a script that uses more than 64 MiB of memory. The call stack is 1 MiB, so deep recursion fails sooner than in Node.
