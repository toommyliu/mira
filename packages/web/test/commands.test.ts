import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { type Order, send } from "../src/commands.ts";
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

test("sends the instance with each command while live", async () => {
  const bodies = recordFetch(() => new Response("{}"));
  const sent = await send({ token, link: live, instance: current.instance }, stop);
  assert.deepEqual(sent, { kind: "ok", setupId: null });
  assert.deepEqual(bodies, [
    { instance: "instance", type: "stop", target: { tabId: 1, revision: 7 } },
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
