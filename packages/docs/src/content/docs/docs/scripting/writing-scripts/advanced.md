---
title: Advanced
description: Script cleanup, available APIs, and runtime limits.
order: 4
---

## Cleanup

Globals, module state, timers, listeners, and subscriptions end with the run.

Game settings and drop, quest, and boost registrations persist after a run by default. Pass `{ temporary: true }` as the last argument to [`Settings.update`](/reference/settings/#update), or to `register` and `configure` on [`Drops`](/reference/drops/#register), [`Quests`](/reference/quests/#register), and [`Player.boosts`](/reference/player/#boosts.register). Mira reverts those changes when the run ends.

Stopping a script or calling [`Script.exit`](/reference/script/#exit) aborts [`Script.signal`](/reference/script/#signal) and skips `catch` blocks. `finally` blocks and Effect finalizers have up to 5 seconds to finish. If JavaScript is still running when you stop the script, Mira can skip cleanup.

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
