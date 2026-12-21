import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import { type Order, blocked, send } from "../src/commands.ts";
import { tabTarget } from "../src/fleet.ts";
import { account, fleet, live, only, token } from "./fixtures.ts";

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

test("names why commands are unavailable for every link that isn't live", () => {
  assert.equal(blocked(live), null);
  assert.equal(blocked({ kind: "paused" }), "Available once Mira reconnects");
  assert.equal(blocked({ kind: "signedOut" }), "Pair this browser again");
});

test("refuses commands without a request while Mira is unreachable", async () => {
  const bodies = recordFetch(() => new Response("{}"));
  for (const kind of ["connecting", "retrying", "paused"] as const) {
    const sent = await send({ token, link: { kind }, instance: current.instance }, stop);
    assert.deepEqual(sent, { kind: "offline", reason: "Available once Mira reconnects" });
  }
  const outdated = await send(
    { token, link: { kind: "outdated" }, instance: current.instance },
    stop,
  );
  assert.deepEqual(outdated, {
    kind: "offline",
    reason: "Reload the page to use the updated Mira",
  });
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
  recordFetch(() => Response.json({ error: "Ana is busy", names: ["Ana"] }, { status: 409 }));
  const sent = await send({ token, link: live, instance: current.instance }, stop);
  assert.deepEqual(sent, { kind: "refused", status: 409, error: "Ana is busy", names: ["Ana"] });
});
