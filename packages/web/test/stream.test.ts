import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { afterEach, beforeEach, mock, test } from "node:test";
import * as Schema from "effect/Schema";

import { API, type Fleet, type LogEvent, TabId } from "../src/api.ts";
import { members } from "../src/fleet.ts";
import { NO_ALIASES, learn, redacted } from "../src/redact.ts";
import {
  ANSWER_MS,
  FOLLOW_TIMEOUT_MS,
  type Link,
  PAUSE_AFTER_MS,
  type Page,
  SILENCE_MS,
  openStream,
} from "../src/stream.ts";
import { FARM, account, fleet, row, setup, token } from "./fixtures.ts";

const tab = Schema.decodeSync(TabId);
const encoder = new TextEncoder();
const frame = (event: string, data: unknown) =>
  encoder.encode(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);

type Connection = {
  send: (event: string, data: unknown) => Promise<void>;
  end: () => Promise<void>;
  aborted: () => boolean;
  page: string | null;
  fleet: string | null;
  log: string | null;
};

function fakeServer() {
  const connections: Connection[] = [];
  const follows: unknown[] = [];
  const followSignals: (AbortSignal | null | undefined)[] = [];
  let status = 200;
  let answer = (_signal?: AbortSignal | null): Promise<Response> =>
    Promise.resolve(new Response(null, { status: 204 }));
  const fetch = async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    if (url === "/api/v1/events/follow") {
      follows.push(JSON.parse(String(init?.body)));
      followSignals.push(init?.signal);
      return answer(init?.signal);
    }
    if (status !== 200) return new Response(null, { status });
    const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
    const writer = writable.getWriter();
    let aborted = false;
    init?.signal?.addEventListener("abort", () => {
      aborted = true;
      void writer.abort(new DOMException("Aborted", "AbortError")).catch(() => undefined);
    });
    connections.push({
      send: (event, data) => writer.write(frame(event, data)),
      end: () => writer.close(),
      aborted: () => aborted,
      page: new Headers(init?.headers).get("Mira-Page"),
      fleet: new Headers(init?.headers).get("Mira-Fleet"),
      log: new Headers(init?.headers).get("Mira-Log"),
    });
    return new Response(readable, { status: 200 });
  };
  return {
    fetch,
    connections,
    follows,
    followSignals,
    refuse: (code: number) => {
      status = code;
    },
    answerFollows: (next: (signal?: AbortSignal | null) => Promise<Response>) => {
      answer = next;
    },
  };
}

function fakePage(hidden = false) {
  let state = hidden;
  const listeners = new Set<() => void>();
  const online = new Set<() => void>();
  const listen = (to: Set<() => void>) => (listener: () => void) => {
    to.add(listener);
    return () => {
      to.delete(listener);
    };
  };
  const page: Page = {
    hidden: () => state,
    onChange: listen(listeners),
    onOnline: listen(online),
  };
  return {
    page,
    set(next: boolean) {
      state = next;
      for (const listener of listeners) listener();
    },
    online() {
      for (const listener of online) listener();
    },
  };
}

const settle = async () => {
  for (let turn = 0; turn < 20; turn += 1) await new Promise((resolve) => setImmediate(resolve));
};

const hello = (streamId: string, api = API) => ({ api, instance: "instance", streamId, time: 40 });

let server = fakeServer();
const realFetch = globalThis.fetch;

beforeEach(() => {
  server = fakeServer();
  globalThis.fetch = server.fetch;
  mock.timers.enable({ apis: ["setTimeout", "Date"] });
});

afterEach(() => {
  globalThis.fetch = realFetch;
  mock.timers.reset();
});

function open(page: Page) {
  const links: Link["kind"][] = [];
  const logs: LogEvent[] = [];
  const fleets: Fleet[] = [];
  let current: Link | null = null;
  const stream = openStream({
    token,
    page,
    listener: {
      link: (link) => {
        links.push(link.kind);
        if (link.kind === "live") current = link;
      },
      fleet: (next) => fleets.push(next),
      servers: () => undefined,
      log: (event) => logs.push(event),
    },
  });
  const live = () => {
    if (current?.kind !== "live") throw new Error("never went live");
    return current;
  };
  return { stream, links, logs, fleets, live };
}

test("follows the chosen tab on the open stream and again after each reconnect", async () => {
  const { stream, links } = open(fakePage().page);
  stream.follow(tab(3));
  await settle();
  assert.deepEqual(server.follows, []);

  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  assert.deepEqual(server.follows, [{ streamId: "first", tabId: 3 }]);

  stream.follow(null);
  await settle();
  stream.follow(tab(5));
  await settle();
  assert.deepEqual(server.follows.slice(1), [
    { streamId: "first", tabId: null },
    { streamId: "first", tabId: 5 },
  ]);
  assert.equal(server.connections.length, 1);

  await server.connections[0]?.end();
  await settle();
  assert.equal(links.at(-1), "retrying");
  mock.timers.tick(1_000);
  await settle();
  assert.equal(server.connections.length, 2);

  await server.connections[1]?.send("hello", hello("second"));
  await settle();
  assert.deepEqual(server.follows.at(-1), { streamId: "second", tabId: 5 });
  assert.deepEqual(links, ["connecting", "live", "retrying", "live"]);
  stream.close();
});

test("a reconnect can start with changes to the last fleet the page received", async () => {
  const { stream, fleets } = open(fakePage().page);
  const first = server.connections[0];
  assert.equal(first?.fleet, null);
  const start = fleet({ revision: 7, accounts: [account("main"), account("alt")] });
  await first.send("hello", hello("first"));
  await first.send("fleet", start);
  await first.end();
  await settle();
  mock.timers.tick(1_000);
  await settle();
  const second = server.connections[1];
  assert.equal(second?.fleet, "instance:7");
  await second.send("hello", hello("second"));
  await second.send("changes", { ...start, revision: 8, accounts: [[1, account("new")]] });
  await settle();
  assert.deepEqual(fleets[1], fleet({ revision: 8, accounts: [account("main"), account("new")] }));
  stream.close();
});

test("reconnects when Mira no longer knows the stream it follows on", async () => {
  const { stream, links } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 404 })));
  stream.follow(tab(3));
  await settle();
  assert.equal(server.connections[0]?.aborted(), true);
  assert.equal(links.at(-1), "retrying");

  server.answerFollows(() => Promise.resolve(new Response(null, { status: 204 })));
  mock.timers.tick(1_000);
  await settle();
  await server.connections[1]?.send("hello", hello("second"));
  await settle();
  assert.deepEqual(server.follows.at(-1), { streamId: "second", tabId: 3 });
  assert.deepEqual(links, ["connecting", "live", "retrying", "live"]);
  stream.close();
});

test("a late answer for a replaced stream does not hold up following on the new one", async () => {
  const { stream, links } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  let answerLate: (response: Response) => void = () => {};
  server.answerFollows(
    () =>
      new Promise((resolve) => {
        answerLate = resolve;
      }),
  );
  stream.follow(tab(3));
  await settle();
  await server.connections[0]?.end();
  await settle();
  mock.timers.tick(1_000);
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 204 })));
  await server.connections[1]?.send("hello", hello("second"));
  await settle();
  assert.deepEqual(server.follows, [
    { streamId: "first", tabId: 3 },
    { streamId: "second", tabId: 3 },
  ]);
  assert.equal(server.followSignals[0]?.aborted, true);

  answerLate(new Response(null, { status: 404 }));
  await settle();
  assert.equal(server.follows.length, 2);
  assert.equal(server.connections[1]?.aborted(), false);
  assert.deepEqual(links, ["connecting", "live", "retrying", "live"]);
  stream.close();
});

test("tries a follow again after Mira is briefly busy", async () => {
  const { stream } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 503 })));
  stream.follow(tab(3));
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 204 })));
  mock.timers.tick(1_000);
  await settle();
  assert.equal(server.follows.length, 2);
  assert.equal(server.connections[0]?.aborted(), false);

  stream.follow(tab(5));
  await settle();
  mock.timers.tick(60_000);
  await settle();
  assert.deepEqual(server.follows.slice(2), [{ streamId: "first", tabId: 5 }]);
  stream.close();
});

test("follows a tab again after an answer was lost while switching away from it", async () => {
  const { stream } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  stream.follow(tab(3));
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 503 })));
  stream.follow(tab(5));
  await settle();
  server.answerFollows(() => Promise.resolve(new Response(null, { status: 204 })));
  stream.follow(tab(3));
  await settle();
  assert.deepEqual(server.follows, [
    { streamId: "first", tabId: 3 },
    { streamId: "first", tabId: 5 },
    { streamId: "first", tabId: 3 },
  ]);
  stream.close();
});

test("cuts off a stalled follow request and retries with the latest tab", async () => {
  const { stream } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  server.answerFollows(
    (signal) =>
      new Promise((_resolve, reject) => {
        signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
      }),
  );
  stream.follow(tab(3));
  await settle();
  stream.follow(tab(5));
  await settle();
  assert.equal(server.follows.length, 1);
  assert.equal(server.followSignals[0]?.aborted, false);

  server.answerFollows(() => Promise.resolve(new Response(null, { status: 204 })));
  mock.timers.tick(FOLLOW_TIMEOUT_MS);
  await settle();
  assert.equal(server.followSignals[0]?.aborted, true);

  mock.timers.tick(1_000);
  await settle();
  assert.deepEqual(server.follows, [
    { streamId: "first", tabId: 3 },
    { streamId: "first", tabId: 5 },
  ]);
  assert.equal(server.connections[0]?.aborted(), false);
  stream.close();
});

test("delivers log pages only for the followed tab", async () => {
  const { stream, logs } = open(fakePage().page);
  stream.follow(tab(3));
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("log", { tabId: 4, lines: [] });
  await server.connections[0]?.send("log", { tabId: 3, lines: [] });
  await settle();
  assert.deepEqual(logs, [{ tabId: 3, lines: [] }]);
  stream.close();
});

test("a reconnect can replay the offered log reset only once", async (t) => {
  const { stream, logs, links } = open(fakePage().page);
  stream.follow(tab(3));
  const page = {
    tabId: 3,
    reset: 0,
    lines: [{ id: 1, at: 42, level: "info", text: "Quest 🗺️".repeat(100) }],
  };
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("log", page);
  await server.connections[0]?.end();
  await settle();
  mock.timers.tick(1_000);
  await t.waitFor(() => assert.equal(server.connections.length, 2));
  const next = server.connections[1];
  assert.equal(next?.log, createHash("sha256").update(JSON.stringify(page)).digest("hex"));
  await next?.send("hello", hello("second"));
  await next?.send("log", null);
  await settle();
  assert.deepEqual(logs, [page, page]);
  await next?.send("log", null);
  await settle();
  assert.equal(links.at(-1), "outdated");
  stream.close();
});

test("gives up on an attempt Mira never answers and tries again", async () => {
  const { stream, links } = open(fakePage().page);
  await settle();
  mock.timers.tick(ANSWER_MS - 1);
  await settle();
  assert.equal(server.connections[0]?.aborted(), false);

  mock.timers.tick(1);
  await settle();
  assert.equal(server.connections[0]?.aborted(), true);
  assert.deepEqual(links, ["connecting", "retrying"]);

  mock.timers.tick(1_000);
  await settle();
  await server.connections[1]?.send("hello", hello("second"));
  await settle();
  mock.timers.tick(ANSWER_MS - 1);
  await server.connections[1]?.send("beat", 55);
  await settle();
  mock.timers.tick(1);
  await settle();
  assert.equal(server.connections[1]?.aborted(), false);
  assert.equal(links.at(-1), "live");
  stream.close();
});

test("an update replaces the rows it names and keeps every other row as it was", async () => {
  const { stream, fleets } = open(fakePage().page);
  const start = fleet({
    accounts: [account("main"), account("alt")],
    tabs: [row({ tabId: 9 })],
    setups: [setup({ id: FARM }), setup()],
  });
  const later = {
    ...start,
    revision: 8,
    accounts: [account("main"), { ...account("alt"), name: "Renamed" }],
  };
  const { accounts, tabs: _tabs, setups: _setups, ...head } = later;
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("fleet", start);
  await server.connections[0]?.send("changes", {
    ...head,
    accounts: [[1, accounts[1]]],
    tabs: [],
    setups: [],
  });
  await settle();
  const [before, after] = fleets;
  assert.ok(before && after);
  assert.deepEqual(after, later);

  const aliases = learn(NO_ALIASES, before);
  const sees = (each: Fleet) => [
    ...members(each),
    ...members(redacted(each, aliases)),
    ...redacted(each, aliases).setups,
  ];
  const seen = sees(before);
  assert.deepEqual(
    sees(after).map((each, at) => each === seen[at]),
    [true, false, true, true, false, true, true, true],
  );
  stream.close();
});

test("activity and place updates keep the rest of the account and manual tab intact", async () => {
  const { stream, fleets } = open(fakePage().page);
  const start = fleet({ accounts: [account("main")], tabs: [row({ tabId: 9 })] });
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("fleet", start);
  await server.connections[0]?.send("changes", {
    ...start,
    revision: 2,
    accounts: [[0, "Waiting"]],
    tabs: [[0, null]],
  });
  const place = { server: "Artix", area: "forest", cell: "r2" };
  await server.connections[0]?.send("changes", {
    ...start,
    revision: 3,
    accounts: [[0, place]],
    tabs: [[0, place]],
  });
  await settle();
  const script = row().script;
  assert.deepEqual(fleets[0], start);
  assert.deepEqual(
    fleets[1],
    fleet({
      revision: 2,
      accounts: [account("main", { script: { ...script, activity: "Waiting" } })],
      tabs: [row({ tabId: 9, script: { ...script, activity: null } })],
    }),
  );
  assert.deepEqual(fleets[2], {
    ...fleets[1],
    revision: 3,
    accounts: [{ ...fleets[1]?.accounts[0], place }],
    tabs: [{ ...fleets[1]?.tabs[0], place }],
  });
  stream.close();
});

test("a resize can append, shift and trim rows without replacing the rest of the fleet", async () => {
  const { stream, fleets } = open(fakePage().page);
  const start = fleet({
    accounts: [account("main"), account("alt"), account("third")],
    tabs: [row({ tabId: 9 })],
    setups: [setup()],
  });
  const next = fleet({
    revision: 2,
    accounts: [account("main"), account("third")],
    setups: [setup(), setup({ id: FARM })],
  });
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("fleet", start);
  await server.connections[0]?.send("changes", {
    ...next,
    accounts: { from: 1, to: 2, rows: [] },
    tabs: { from: 0, to: 1, rows: [] },
    setups: { from: 1, to: 1, rows: [next.setups[1]] },
  });
  await settle();
  assert.deepEqual(fleets[1], next);
  assert.equal(fleets[1]?.accounts[1], fleets[0]?.accounts[2]);
  assert.equal(fleets[1]?.setups[0], fleets[0]?.setups[0]);
  stream.close();
});

test("asks for a reload when Mira names changed rows before sending any", async () => {
  const { stream, links } = open(fakePage().page);
  const { accounts: _, ...head } = fleet({});
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.send("changes", { ...head, accounts: [] });
  await settle();
  assert.equal(links.at(-1), "outdated");
  stream.close();
});

test("beats keep a quiet stream open and 15 silent seconds end it", async () => {
  const { stream, links, live } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  const first = live();
  assert.equal(first.time(), 40);
  mock.timers.tick(SILENCE_MS - 1);
  assert.equal(first.time(), 54);
  await server.connections[0]?.send("beat", 55);
  await settle();
  assert.equal(first.time(), 55);

  mock.timers.tick(SILENCE_MS - 1);
  await settle();
  assert.deepEqual([links.at(-1), first.lost.aborted], ["live", false]);
  mock.timers.tick(1);
  await settle();
  assert.deepEqual([links.at(-1), first.lost.aborted], ["retrying", true]);
  assert.equal(server.connections[0]?.aborted(), true);
  stream.close();
});

test("a stream that ends on its own is lost too", async () => {
  const { stream, links, live } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  await server.connections[0]?.end();
  await settle();
  assert.deepEqual([links.at(-1), live().lost.aborted], ["retrying", true]);
  stream.close();
});

test("letting go of the stream on purpose doesn't call it lost", async () => {
  const visibility = fakePage();
  const { stream, links, live } = open(visibility.page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  visibility.set(true);
  mock.timers.tick(PAUSE_AFTER_MS);
  await settle();
  mock.timers.tick(SILENCE_MS);
  await settle();
  assert.deepEqual([links.at(-1), live().lost.aborted], ["paused", false]);
  stream.close();
});

test("coming back online reconnects at once but leaves a live stream alone", async () => {
  const network = fakePage();
  const { stream, links } = open(network.page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  network.online();
  await settle();
  assert.equal(server.connections.length, 1);

  server.refuse(503);
  await server.connections[0]?.end();
  await settle();
  for (const wait of [1_000, 2_000, 4_000]) {
    mock.timers.tick(wait);
    await settle();
  }
  server.refuse(200);
  network.online();
  await settle();
  await server.connections[1]?.send("hello", hello("second"));
  await settle();
  assert.equal(links.at(-1), "live");
  stream.close();
});

test("a page that slept past the silence limit reconnects as soon as it wakes", async () => {
  for (const wake of [
    (page: ReturnType<typeof fakePage>) => page.set(false),
    (page: ReturnType<typeof fakePage>) => page.online(),
  ]) {
    const phone = fakePage();
    const from = server.connections.length;
    const { stream, links, live } = open(phone.page);
    await server.connections[from]?.send("hello", hello("first"));
    await settle();

    mock.timers.setTime(Date.now() + SILENCE_MS - 1);
    wake(phone);
    await settle();
    assert.equal(server.connections.length, from + 1);

    mock.timers.setTime(Date.now() + 1);
    wake(phone);
    await settle();
    assert.equal(server.connections.length, from + 2);
    assert.equal(server.connections[from]?.aborted(), true);
    assert.equal(live().lost.aborted, true);
    await server.connections[from + 1]?.send("hello", hello("second"));
    await settle();
    assert.deepEqual(links, ["connecting", "live", "connecting", "live"]);
    assert.equal(server.connections[from]?.page, server.connections[from + 1]?.page);
    assert.notEqual(server.connections[from]?.page, null);
    stream.close();
  }
});

test("reconnecting by hand replaces an attempt that is still waiting for Mira", async () => {
  const { stream, links } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first"));
  await server.connections[0]?.end();
  await settle();
  mock.timers.tick(1_000);
  await settle();
  assert.equal(server.connections.length, 2);

  const reconnected = stream.reconnect();
  await settle();
  assert.equal(server.connections[1]?.aborted(), true);
  assert.equal(server.connections.length, 3);
  await server.connections[2]?.send("hello", hello("third"));
  await reconnected;
  assert.deepEqual(links, ["connecting", "live", "retrying", "live"]);

  await stream.reconnect();
  mock.timers.tick(ANSWER_MS - 1);
  await server.connections[2]?.send("beat", 55);
  await settle();
  mock.timers.tick(1);
  await settle();
  assert.equal(server.connections.length, 3);
  assert.equal(server.connections[2]?.aborted(), false);
  stream.close();
});

test("a failed reconnect by hand ends and goes back to trying every second", async () => {
  const { stream, links } = open(fakePage().page);
  server.refuse(503);
  await server.connections[0]?.end();
  await settle();
  for (const wait of [1_000, 2_000, 4_000]) {
    mock.timers.tick(wait);
    await settle();
  }

  await stream.reconnect();
  assert.equal(links.at(-1), "retrying");
  server.refuse(200);
  mock.timers.tick(1_000);
  await settle();
  assert.equal(server.connections.length, 2);
  stream.close();
});

test("showing the page again replaces an attempt that is still waiting for Mira", async () => {
  const visibility = fakePage();
  const { stream, links } = open(visibility.page);
  await settle();
  visibility.set(true);
  visibility.set(false);
  await settle();
  assert.equal(server.connections[0]?.aborted(), true);
  assert.equal(server.connections.length, 2);

  await server.connections[1]?.end();
  await settle();
  mock.timers.tick(1_000);
  await settle();
  assert.equal(links.at(-1), "retrying");
  assert.equal(server.connections.length, 3);
  visibility.set(true);
  visibility.set(false);
  await settle();
  assert.equal(server.connections[2]?.aborted(), true);
  assert.equal(server.connections.length, 4);
  stream.close();
});

test("ignores what a replaced attempt still delivers", async () => {
  const late = new TransformStream<Uint8Array, Uint8Array>();
  globalThis.fetch = () => Promise.resolve(new Response(late.readable));
  const { stream, links } = open(fakePage().page);
  await settle();
  globalThis.fetch = server.fetch;
  void stream.reconnect();
  await late.writable.getWriter().write(frame("hello", hello("replaced")));
  await settle();
  assert.equal(links.includes("live"), false);

  await server.connections[0]?.send("hello", hello("second"));
  await settle();
  assert.equal(links.at(-1), "live");
  stream.close();
});

test("a reconnect by hand ends when showing the page again replaces it", async () => {
  const visibility = fakePage();
  const { stream } = open(visibility.page);
  await server.connections[0]?.end();
  await settle();
  const replaced = stream.reconnect();
  visibility.set(true);
  visibility.set(false);
  await replaced;
  stream.close();
});

test("reconnecting by hand works while the first attempt after a hidden page hangs", async () => {
  const visibility = fakePage();
  const { stream, links } = open(visibility.page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();
  visibility.set(true);
  mock.timers.tick(PAUSE_AFTER_MS);
  visibility.set(false);
  await settle();
  assert.equal(links.at(-1), "connecting");

  void stream.reconnect();
  await settle();
  assert.equal(server.connections[1]?.aborted(), true);
  await server.connections[2]?.send("hello", hello("third"));
  await settle();
  assert.equal(links.at(-1), "live");
  stream.close();
});

test("lets go of the stream 10 s after the page hides and reconnects once it shows", async () => {
  const visibility = fakePage();
  const { stream, links } = open(visibility.page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();

  visibility.set(true);
  mock.timers.tick(PAUSE_AFTER_MS - 1);
  await settle();
  assert.equal(server.connections[0]?.aborted(), false);
  assert.equal(links.at(-1), "live");

  mock.timers.tick(1);
  await settle();
  assert.equal(server.connections[0]?.aborted(), true);
  assert.equal(links.at(-1), "paused");
  mock.timers.tick(60_000);
  await settle();
  assert.equal(server.connections.length, 1);

  visibility.set(false);
  await settle();
  assert.equal(server.connections.length, 2);
  assert.equal(links.at(-1), "connecting");
  stream.close();
});

test("keeps the stream when the page shows again within 10 s", async () => {
  const visibility = fakePage();
  const { stream, links } = open(visibility.page);
  await server.connections[0]?.send("hello", hello("first"));
  await settle();

  visibility.set(true);
  mock.timers.tick(PAUSE_AFTER_MS - 1);
  visibility.set(false);
  await server.connections[0]?.send("beat", 55);
  await settle();
  mock.timers.tick(PAUSE_AFTER_MS);
  await settle();
  assert.equal(server.connections.length, 1);
  assert.equal(server.connections[0]?.aborted(), false);
  assert.deepEqual(links, ["connecting", "live"]);
  stream.close();
});

test("stops for good when Mira speaks a newer API", async () => {
  const { stream, links } = open(fakePage().page);
  await server.connections[0]?.send("hello", hello("first", API + 1));
  await settle();
  mock.timers.tick(60_000);
  await settle();
  assert.equal(links.at(-1), "outdated");
  assert.equal(server.connections.length, 1);
  stream.close();
});

test("stops for good when the device is signed out", async () => {
  server.refuse(401);
  const { stream, links } = open(fakePage().page);
  await settle();
  mock.timers.tick(60_000);
  await settle();
  assert.deepEqual(links, ["connecting", "signedOut"]);
  stream.close();
});
