import assert from "node:assert/strict";
import { test } from "node:test";

import { createMira } from "../demo/mira.ts";
import { type Fleet, Status, type Trigger, decodeFleet } from "../src/api.ts";
import type { Order } from "../src/commands.ts";

function demo() {
  const mira = createMira({ fleet() {}, log() {} });
  const fleet = (): Fleet => {
    const decoded = decodeFleet(JSON.stringify(mira.fleet()));
    if (decoded._tag === "Failure") throw new Error(String(decoded.cause));
    return decoded.value;
  };
  const row = (name: string) => {
    const found = fleet().accounts.find((each) => each.name === name);
    assert(found);
    return found;
  };
  const setup = (name: string) => {
    const found = fleet().setups.find((each) => each.name === name);
    assert(found);
    return found;
  };
  return { fleet, row, setup, send: (order: Order) => mira.send(order) };
}

test("the demo shows an account in every status", () => {
  const shown = new Set(
    demo()
      .fleet()
      .accounts.map((each) => each.status),
  );
  assert.deepEqual(
    [...Status.literals].filter((status) => !shown.has(status)),
    [],
  );
});

test("stopping a demo script holds its queue until it's resumed", () => {
  const { row, send } = demo();
  const { tabId } = row("Ruby");
  assert(tabId !== null);
  const [next] = row("Ruby").queue.waiting;
  send({ type: "stop", target: { tabId, revision: 1 } });
  assert.equal(row("Ruby").status, "idle");
  assert.equal(row("Ruby").queue.paused, true);
  send({ type: "resume_queue", tabId, revision: 1 });
  assert.equal(row("Ruby").script?.name, next?.name);
});

test("a demo script can be skipped only while its queue is playing", () => {
  const { row, send } = demo();
  const { tabId } = row("Ruby");
  assert(tabId !== null);
  assert(row("Ruby").actions.includes("skip_current"));
  send({ type: "pause_queue", tabId, revision: 1 });
  assert(!row("Ruby").actions.includes("skip_current"));
});

test("moving a demo job puts it where its new neighbor was", () => {
  const { row, send } = demo();
  const { tabId, queue } = row("Ruby");
  const [first, second, third] = queue.waiting;
  assert(tabId !== null && first && second && third);
  send({ type: "move_queued", tabId, revision: 1, jobId: first.id, toIndex: second.index });
  assert.deepEqual(
    row("Ruby").queue.waiting.map((each) => each.id),
    [second.id, first.id, third.id],
  );
});

test("starting a demo setup asks about busy accounts, then queues behind them", () => {
  const { row, setup, send } = demo();
  const { id, name } = setup("Gold farm");
  assert.deepEqual(send({ type: "start_setup", setupId: id, name }), {
    status: 409,
    body: { error: "Some accounts already have scripts.", names: ["Onyx"], confirm: "demo" },
  });
  assert.equal(send({ type: "start_setup", setupId: id, name, conflicts: "enqueue" }).status, 204);
  assert.deepEqual(
    row("Onyx").queue.waiting.map((each) => each.name),
    ["Farm gold"],
  );
  assert.equal(row("Jade").statusLabel, "Running");
  assert.equal(row("Citrine").statusLabel, "Starting");
});

test("duplicating a demo setup copies everything but its schedule", () => {
  const { setup, send } = demo();
  const original = setup("Daily bosses");
  send({ type: "duplicate_setup", setupId: original.id, accountsRevision: 1 });
  send({ type: "duplicate_setup", setupId: original.id, accountsRevision: 1 });
  const copy = setup("Daily bosses copy");
  assert.deepEqual(copy.steps, original.steps);
  assert.deepEqual(copy.members, original.members);
  assert.notEqual(original.planned, null);
  assert.equal(copy.planned, null);
  setup("Daily bosses copy 2");
});

test("a demo schedule next runs on a chosen day at the time it starts", () => {
  const { setup, send } = demo();
  const next = (trigger: Trigger) => {
    send({ type: "set_schedule", setupId: setup("Gold farm").id, accountsRevision: 1, trigger });
    const run = setup("Gold farm").planned?.next;
    assert(run?.kind === "at");
    const at = new Date(run.at);
    assert(at.getTime() > Date.now());
    return [at.getDay(), at.getHours(), at.getMinutes()];
  };
  assert.deepEqual(next({ at: "21:05:00", days: ["Fri"] }), [5, 21, 5]);
  assert.deepEqual(next({ at: "06:30:00", days: ["Mon"] }), [1, 6, 30]);
});

test("bulk previews follow demo run inputs and sign matching accounts back in", () => {
  const { row, send } = demo();
  const ruby = row("Ruby");
  const amber = row("Amber");
  const scriptId = ruby.script?.id;
  assert(scriptId);
  const values = {
    boss: "Ultra Engineer",
    kills: 3,
    items: ["Aura", "Insignia"],
    rarity: ["Rare"],
    bank: true,
    room: "Private",
  };
  const preview = (kills: number) =>
    send({
      type: "plan_run",
      accounts: [ruby.id, amber.id],
      scriptId,
      values: { ...values, kills },
      same: "leave",
    }).body;
  const run = (account: typeof ruby, effect: "stops" | "logsIn", kills: number) =>
    send({
      type: "run_account",
      target: {
        accountId: account.id,
        accountsRevision: 1,
        tabId: account.tabId,
        revision: account.revision,
        inputsRevision: 0,
        launchJob: null,
        same: "leave",
        effect,
      },
      scriptId,
      inputs: { kind: "overrides", values: { ...values, kills } },
    });
  assert.deepEqual(preview(3), { effects: ["stays", "logsIn"] });
  assert.deepEqual(preview(8), { effects: ["stops", "stops"] });
  assert.equal(run(ruby, "stops", 8).status, 204);
  assert.deepEqual(preview(8), { effects: ["stays", "stops"] });
  assert.equal(run(amber, "logsIn", 3).status, 204);
  assert.equal(row("Amber").login, "loggingIn");
  assert.deepEqual(row("Amber").queue, amber.queue);
});

test("a bulk preview compares the inputs supplied to a waiting demo run", () => {
  const { row, send } = demo();
  const { id, tabId, revision, blocker, script } = row("Lapis");
  assert(tabId !== null && revision !== null && script?.id);
  assert(blocker?.kind === "missingInput" && blocker.jobId !== undefined);
  const values = { boss: "Binky", kills: 8, rarity: ["Rare", "Legendary"] };
  const scriptId = script.id;
  const answer = { tabId, revision, jobId: blocker.jobId, scriptId, values };
  assert.equal(send({ type: "answer_inputs", ...answer }).status, 204);
  assert.deepEqual(
    send({
      type: "plan_run",
      accounts: [id],
      scriptId,
      values: { ...values, rarity: ["Legendary", "Rare"] },
      same: "leave",
    }).body,
    {
      effects: ["stays"],
    },
  );
});
