import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { type Order, send, sendAll } from "../src/commands.ts";
import { tabTarget } from "../src/fleet.ts";
import type { Link } from "../src/stream.ts";
import { FARM, account, fleet, live, only, token } from "./fixtures.ts";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

function recordFetch(response: () => Response) {
  const bodies: unknown[] = [];
  globalThis.fetch = async (_input, init) => {
    bodies.push(JSON.parse(String(init?.body)));
    return response();
  };
  return bodies;
}

const current = fleet({ accounts: [account("ana")] });
const target = tabTarget(only(current.accounts));
if (target === null) throw new Error("fixture has a tab");
const stop: Order = { type: "stop", target };

test("refuses commands without a request until Mira is live", async () => {
  const bodies = recordFetch(() => new Response("{}"));
  const cases: readonly (readonly [Link, string])[] = [
    [{ kind: "connecting" }, "Available once Mira reconnects"],
    [{ kind: "retrying" }, "Available once Mira reconnects"],
    [{ kind: "paused" }, "Available once Mira reconnects"],
    [{ kind: "outdated" }, "Reload the page to use the updated Mira"],
    [{ kind: "signedOut" }, "Pair this browser again"],
  ];
  for (const [link, reason] of cases) {
    const sent = await send({ token, link, instance: current.instance }, stop);
    assert.deepEqual(sent, { kind: "offline", reason });
  }
  assert.deepEqual(bodies, []);
});

test("sends the instance and the time it was sent with each command while live", async () => {
  const bodies = recordFetch(() => new Response("{}"));
  const sent = await send({ token, link: live, instance: current.instance }, stop);
  assert.deepEqual(sent, { kind: "ok", setupId: null });
  assert.deepEqual(bodies, [
    { instance: "instance", sentAt: 40, type: "stop", target: { tabId: 1, revision: 7 } },
  ]);
});

test("reports refusals with the server's words instead of success", async () => {
  const refused = async (status: number, body: unknown) => {
    recordFetch(() => Response.json(body, { status }));
    return send({ token, link: live, instance: current.instance }, stop);
  };
  assert.deepEqual(await refused(409, { error: "Ana is busy", names: ["Ana"], confirm: "c1" }), {
    kind: "refused",
    status: 409,
    error: "Ana is busy",
    names: ["Ana"],
    confirm: "c1",
  });
  assert.deepEqual(await refused(404, { error: "This tab closed." }), {
    kind: "refused",
    status: 404,
    error: "This tab closed.",
    names: [],
    confirm: null,
  });
});

test("sends every order in one request and matches each answer to its order", async () => {
  const jobs = [{ order: stop }, { order: { type: "restart", ...target } }] satisfies {
    order: Order;
  }[];
  const bodies = recordFetch(() =>
    Response.json([
      { status: 200, body: null },
      { status: 404, body: { error: "This tab closed." } },
    ]),
  );
  const context = { token, link: live, instance: current.instance };
  const gone = { status: 404, error: "This tab closed.", names: [], confirm: null };
  assert.deepEqual(await sendAll(context, jobs), [
    { ...jobs[0], sent: { kind: "ok", setupId: null } },
    { ...jobs[1], sent: { kind: "refused", ...gone } },
  ]);
  assert.deepEqual(bodies, [
    { instance: "instance", sentAt: 40, commands: [stop, { type: "restart", ...target }] },
  ]);
  assert.deepEqual(await sendAll(context, []), []);
  assert.equal(bodies.length, 1);
});

test("reports every order as failed when the whole request fails", async () => {
  const jobs = [{ order: stop }, { order: stop }];
  const sent = async (response: Response, link: Link = live) => {
    recordFetch(() => response);
    const answered = await sendAll({ token, link, instance: current.instance }, jobs);
    return answered.map((each) => each.sent.kind);
  };
  assert.deepEqual(await sent(Response.json({ error: "Too large." }, { status: 413 })), [
    "refused",
    "refused",
  ]);
  assert.deepEqual(await sent(new Response("[{", { status: 200 })), ["unreachable", "unreachable"]);
  assert.deepEqual(await sent(Response.json([{ status: 200, body: null }])), ["ok", "unreachable"]);
  const cutOff = new ReadableStream({
    start: (body) => body.error(new DOMException("", "AbortError")),
  });
  assert.deepEqual(await sent(new Response(cutOff)), ["unreachable", "unreachable"]);
  assert.deepEqual(await sent(new Response(), { kind: "retrying" }), ["offline", "offline"]);
});

test("stops waiting on a lost connection without cancelling what Mira may have started", async () => {
  const signals: (AbortSignal | null | undefined)[] = [];
  globalThis.fetch = (_input, init) => {
    signals.push(init?.signal);
    return new Promise(() => undefined);
  };
  const connection = new AbortController();
  const link = { ...live, lost: connection.signal };
  const context = { token, link, instance: current.instance };
  const pending = Promise.all([send(context, stop), sendAll(context, [{ order: stop }])]);
  connection.abort();
  const lost = {
    kind: "offline",
    reason: "Lost the connection to Mira. Check the latest status before trying again.",
  };
  assert.deepEqual(await pending, [lost, [{ order: stop, sent: lost }]]);
  assert.deepEqual(
    signals.map((signal) => signal?.aborted ?? false),
    [false, false],
  );
});

test("hands back the ID of a new setup", async () => {
  const create: Order = {
    type: "create_setup",
    accountsRevision: 3,
    setup: { name: "Farm", steps: [], members: [], launch: { grid: false, newWindow: false } },
  };
  recordFetch(() => Response.json({ setupId: FARM }));
  const sent = await send({ token, link: live, instance: current.instance }, create);
  assert.deepEqual(sent, { kind: "ok", setupId: FARM });
});
