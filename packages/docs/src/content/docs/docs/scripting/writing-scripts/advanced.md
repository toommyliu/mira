---
title: Advanced
description: Script cleanup, available APIs, and runtime limits.
order: 4
---

## Cleanup

Module state, timers, listeners, and subscriptions are cleared automatically when a run ends.

Game settings and drop, quest, and boost registrations stay active after a script finishes by default. Pass `{ temporary: true }` to [`Settings.update`](/reference/settings/#update) or to `register` and `configure` on [`Drops`](/reference/drops/#register), [`Quests`](/reference/quests/#register), and [`Player.boosts`](/reference/player/#boosts.register) to revert those changes when the run ends.

Stopping a script or calling [`Script.exit`](/reference/script/#exit) aborts [`Script.signal`](/reference/script/#signal) and skips `catch` blocks, giving `finally` blocks and Effect finalizers up to 5 seconds to finish (though cleanup can be skipped if JavaScript is busy running synchronously when you stop it).

## Runtime environment

Scripts run in an embedded JavaScript engine rather than Node or a browser, so DOM APIs, `fetch`, `WebSocket`, `URL`, `crypto`, `Intl`, Node built-ins, and npm packages aren't available. Use [`mira/fs`](/reference/fs/) for files and [`mira/http`](/reference/http/) for HTTP requests.

These globals are provided:

- `console` (`log`, `debug`, `info`, `warn`, `error`), routed to **Log**
- `setTimeout`, `setInterval`, `clearTimeout`, `clearInterval`, and `queueMicrotask`
- `performance.now()` (milliseconds since the run started)
- `AbortController` and `AbortSignal`
- `TextEncoder` and `TextDecoder` (UTF-8)
- `atob` and `btoa`

## TypeScript syntax

Mira strips types at load time without type-checking, so [set up your editor](/docs/scripting/writing-scripts/basics/#set-up-your-editor) to catch errors early. Use `import type` for type-only imports, and prefer `as const` objects over `enum`:

```ts
const Mode = { Hunt: "hunt", Rest: "rest" } as const;
type Mode = (typeof Mode)[keyof typeof Mode];
```

## Effect

Mira bundles [Effect](https://effect.website/docs) 4.1.2. You can import `effect` and its top-level submodules like `effect/Schedule`, though deeper subpaths like `effect/http/HttpClient` aren't included.

## Limits

Each run has 64 MiB of memory, a 1 MiB call stack, and a 5-second limit on synchronous execution without yielding. If a script does heavy computation in a tight loop, yield occasionally (for example, `yield* Script.sleep(1)`).
