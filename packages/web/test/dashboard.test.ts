import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";

import {
  Action,
  Login,
  Phase,
  type PairResult,
  type Sent,
  type SetupSent,
  type Snapshot,
  command,
  decodeSnapshot,
  pair,
  setupCommand,
} from "../src/api.ts";
import {
  canStart,
  canStop,
  character,
  login,
  place,
  progress,
  queue,
  script,
  tone,
} from "../src/format.ts";
import commands from "./fixtures/commands.json" with { type: "json" };
import empty from "./fixtures/empty.json" with { type: "json" };
import fixture from "./fixtures/snapshot.json" with { type: "json" };

function snapshot(payload: unknown = fixture): Snapshot {
  const decoded = decodeSnapshot(JSON.stringify(payload));
  assert.equal(decoded._tag, "Success");
  return decoded.value;
}

function withSetupId(id: string): string {
  const [setup] = fixture.setups;
  return JSON.stringify({ ...fixture, setups: [{ ...setup, id }] });
}

test("the dashboard decodes every snapshot field, phase and action", () => {
  assert.deepEqual(snapshot(empty), empty);
  const data = snapshot();
  assert.deepEqual(data, fixture);
  assert.deepEqual(new Set(data.tabs.map((tab) => tab.login)), new Set(Login.literals));
  assert.deepEqual(
    new Set(data.tabs.flatMap((tab) => tab.script?.phase ?? [])),
    new Set(Phase.literals),
  );
  assert.deepEqual(
    new Set(data.tabs.flatMap((tab) => tab.actions ?? [])),
    new Set(Action.literals),
  );
});

for (const id of ["", "broken", "1"]) {
  test(`a snapshot is refused when a setup's id is ${JSON.stringify(id)}`, () => {
    assert.equal(decodeSnapshot(withSetupId(id))._tag, "Failure");
  });
}

for (const id of ["6f9619ff-8b86-4d01-b42d-00cf4fc964ff", "6F9619FF-8B86-4D01-B42D-00CF4FC964FF"]) {
  test(`a snapshot keeps the setup id ${id}`, () => {
    const decoded = decodeSnapshot(withSetupId(id));
    assert.equal(decoded._tag, "Success");
    assert.equal(decoded.value.setups?.[0]?.id, id);
  });
}

test("tab details and statuses reflect the snapshot", () => {
  const { tabs } = snapshot();
  const [main, alt] = tabs;
  assert.ok(main && alt);
  assert.equal(character(main), "ArchPaladin · level 100");
  assert.equal(place(main), "battleon-2 · Enter");
  assert.equal(queue(main), "2 queued");
  assert.equal(queue(alt), "1 queued, paused");
  assert.deepEqual(
    tabs.map((tab) => [login(tab), script(tab, 1_700_000_180_000), tone(tab)]),
    [
      ["Online", "Hunt · running 1m", "good"],
      ["Login failed", "Hunt · failed", "danger"],
      ["Logging in, try 2 of 3", null, "neutral"],
      ["Loading 35%", null, "neutral"],
      ["Retrying login, 3 of 5", "hunt.ts · queued", "warning"],
      ["Choosing a server", null, "warning"],
      ["Reconnecting", null, "warning"],
      ["Disconnected", null, "danger"],
      ["Game stopped", null, "danger"],
      ["Online", "hunt.ts · needs input", "warning"],
      ["Online", "hunt.ts · stopping", "neutral"],
      ["Online", "hunt.ts · finished", "neutral"],
      ["Online", "hunt.ts · stopped", "neutral"],
    ],
  );
});

test("setups show their progress and offer only the orders they can take", () => {
  assert.deepEqual(
    snapshot().setups?.map((setup) => ({
      progress: progress(setup),
      start: canStart(setup),
      stop: canStop(setup),
    })),
    [
      {
        progress: "hunt.ts + 1 more · 1 of 4 running · 2 waiting · 1 done",
        start: true,
        stop: true,
      },
      { progress: "daily.ts · 0 of 1 running · 1 done", start: true, stop: false },
      { progress: "daily.ts · 0 of 1 running", start: true, stop: false },
      { progress: "No scripts · 0 of 1 running", start: false, stop: false },
      { progress: "boss.ts · 0 of 1 running · 1 waiting", start: true, stop: true },
    ],
  );
});

test("a setup without accounts can't start", () => {
  const setup = snapshot().setups?.[0];
  assert.ok(setup);
  assert.equal(canStart({ ...setup, members: 0 }), false);
});

type Reply = { status: number; body?: unknown };

function respond(t: TestContext, { status, body }: Reply) {
  const send: typeof fetch = () => Promise.resolve(new Response(JSON.stringify(body), { status }));
  const transport = t.mock.method(globalThis, "fetch", send);
  return () => {
    const calls = transport.mock.calls;
    assert.equal(calls.length, 1);
    transport.mock.resetCalls();
    const [call] = calls;
    assert.ok(call);
    const [path, init] = call.arguments;
    assert.equal(init?.method, "POST");
    assert.equal(new Headers(init?.headers).get("Content-Type"), commands.contentType);
    assert.ok(typeof init?.body === "string");
    const payload: unknown = JSON.parse(init.body);
    return { path, body: payload };
  };
}

test("tab actions send the displayed id, revision and selected script", async (t) => {
  const request = respond(t, commands.tabReplies.sent);
  for (const tab of snapshot().tabs) {
    for (const action of tab.actions ?? []) {
      const selected = action === "run" ? "hunt" : action === "replace" ? "daily" : undefined;
      assert.equal(await command("token", tab.id, action, tab.revision, selected), "sent");
      assert.deepEqual(request(), commands.tabs[action]);
    }
  }
});

test("setup orders send the displayed id and name with any conflict choice", async (t) => {
  const request = respond(t, commands.setupReplies.sent);
  const [farm, daily] = snapshot().setups ?? [];
  assert.ok(farm && daily);
  await setupCommand("token", farm, { action: "start" });
  assert.deepEqual(request(), commands.setups.start);
  await setupCommand("token", farm, {
    action: "start",
    conflicts: "replace",
    confirm: "example-confirm",
  });
  assert.deepEqual(request(), commands.setups.replace);
  await setupCommand("token", farm, { action: "start", conflicts: "enqueue" });
  assert.deepEqual(request(), commands.setups.enqueue);
  await setupCommand("token", daily, { action: "start", conflicts: "skip" });
  assert.deepEqual(request(), commands.setups.skip);
  await setupCommand("token", farm, { action: "stop" });
  assert.deepEqual(request(), commands.setups.stop);
});

for (const [result, reply] of Object.entries(commands.tabReplies satisfies Record<Sent, Reply>)) {
  test(`tab command returns ${result}`, async (t) => {
    const request = respond(t, reply);
    assert.equal(await command("token", "abc-14", "run", 18, "hunt"), result);
    assert.deepEqual(request(), commands.tabs.run);
  });
}

for (const [kind, reply] of Object.entries(
  commands.setupReplies satisfies Record<SetupSent["kind"], Reply>,
)) {
  test(`setup command returns ${kind}`, async (t) => {
    const request = respond(t, reply);
    const farm = snapshot().setups?.[0];
    assert.ok(farm);
    const result = await setupCommand("token", farm, { action: "start" });
    assert.deepEqual(request(), commands.setups.start);
    assert.deepEqual(
      result,
      kind === "conflicts"
        ? { kind, names: ["Main", "Alt"], confirm: "example-confirm" }
        : { kind },
    );
  });
}

for (const confirm of [undefined, ""]) {
  test(`setup conflicts are refused when confirm is ${JSON.stringify(confirm)}`, async (t) => {
    const { status, body } = commands.setupReplies.conflicts;
    respond(t, { status, body: { ...body, confirm } });
    const farm = snapshot().setups?.[0];
    assert.ok(farm);
    assert.deepEqual(await setupCommand("token", farm, { action: "start" }), { kind: "failed" });
  });
}

for (const [kind, reply] of Object.entries(
  commands.pairReplies satisfies Record<Exclude<PairResult["kind"], "paired">, Reply>,
)) {
  test(`pairing returns ${kind}`, async (t) => {
    const request = respond(t, reply);
    t.mock.getter(globalThis, "localStorage", () => ({ getItem: () => null }));
    assert.deepEqual(await pair("example-grant"), { kind });
    assert.deepEqual(request(), commands.pair);
  });
}
