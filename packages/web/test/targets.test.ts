import assert from "node:assert/strict";
import { test } from "node:test";

import { type Member, members } from "../src/fleet.ts";
import {
  type Keys,
  firstPicks,
  keysOf,
  quickPicks,
  rowNote,
  runSummary,
  tick,
} from "../src/targets.ts";
import { account, fleet, only, setup } from "./fixtures.ts";

const free = { script: null, status: "idle", statusLabel: "Idle", actions: ["run"] };
const closed = { ...free, presence: "closed", login: "offline", tabId: null, revision: null };
const MIRA = fleet({
  accounts: [
    account("busy"),
    account("free", free),
    account("joining", {
      ...free,
      login: "loggingIn",
      status: "starting",
      statusLabel: "Starting",
    }),
    account("closed", { ...closed, status: "offline", statusLabel: "Offline" }),
    account("held", { ...free, actions: ["enqueue"], runEffect: "clears" }),
  ],
  setups: [
    setup({ name: "Daily", members: ["busy", "closed"] }),
    setup({ id: "6f9619ff-8b86-4d01-b42d-00cf4fc964ff", name: "Empty" }),
  ],
});
const POOL = members(MIRA);
const named = (...names: string[]) => POOL.filter(({ name }) => names.includes(name));
const namesIn = (keys: Keys) =>
  POOL.filter((member) => [...keysOf([member])].every((key) => keys.has(key))).map(
    ({ name }) => name,
  );

test("quick picks offer accounts by state, then by setup", () => {
  const { states, setups } = quickPicks(POOL, MIRA, { kind: "all" });
  const shown = [...states, ...setups].map(({ label, members }) => [label, namesIn(members)]);
  assert.deepEqual(shown, [
    ["Ready to run", ["free"]],
    ["Online", ["busy", "free", "held"]],
    ["Daily", ["busy", "closed"]],
  ]);
  const subset = named("free", "closed");
  const daily = only(quickPicks(subset, MIRA, { kind: "all" }).setups);
  assert.deepEqual(daily.members, keysOf(named("closed")));
});

test("a setup's own dialog offers no setups to pick from", () => {
  const id = MIRA.setups[0]?.id;
  assert.ok(id);
  assert.deepEqual(quickPicks(POOL, MIRA, { kind: "setup", id }).setups, []);
});

test("a row says what an account is doing, then what running would do to it", () => {
  const note = (name: string, picked: boolean) => rowNote(only(named(name)), picked)?.text ?? null;
  const notes = POOL.map(({ name }) => [name, note(name, false), note(name, true)]);
  assert.deepEqual(notes, [
    ["busy", "Hunt", "Stops Hunt"],
    ["free", null, null],
    ["joining", "Starting", "Starting"],
    ["closed", "Offline", "Opens first"],
    ["held", "Idle", "Clears its queue"],
  ]);
});

test("the summary counts scripts and accounts instead of naming them", () => {
  const summary = (...names: string[]) => runSummary(named(...names));
  assert.equal(summary(), "");
  assert.equal(summary("free", "joining"), "");
  assert.equal(summary("busy"), "Running now stops the current script.");
  assert.equal(summary("closed"), "Opens the account first.");
  assert.equal(summary("free", "closed"), "Opens 1 account first.");
  assert.equal(summary("busy", "closed"), "Running now stops 1 script and opens 1 account first.");
  const many: Member[] = [...named("busy"), ...named("busy"), ...named("closed", "free")];
  assert.equal(runSummary(many), "Running now stops 2 scripts and opens 1 account first.");
});

test("Run… starts with the free accounts shown, else any free account, else closed ones", () => {
  const first = (shown: Keys | null, pool = POOL) => namesIn(firstPicks(pool, shown));
  assert.deepEqual(first(null), ["free"]);
  assert.deepEqual(first(keysOf(named("busy", "free", "closed"))), ["free"]);
  assert.deepEqual(first(keysOf(named("busy", "closed"))), ["closed"]);
  assert.deepEqual(first(keysOf(named("busy"))), ["free"]);
  assert.deepEqual(first(null, named("busy", "closed")), ["closed"]);
  assert.deepEqual(first(null, named("busy", "held")), []);
});

test("ticking reaches every account between the last one and this one, both ways", () => {
  const order = ["a", "b", "c", "d"];
  const after = (before: string[], key: string, on: boolean, from: string | null) =>
    [...tick(order, new Set(before), { key, on, from })].sort();
  assert.deepEqual(after(["a"], "c", true, null), ["a", "c"]);
  assert.deepEqual(after(["a"], "c", true, "a"), ["a", "b", "c"]);
  assert.deepEqual(after(["a", "b", "c", "d"], "b", false, "d"), ["a"]);
  assert.deepEqual(after(["a"], "c", true, "gone"), ["a", "c"]);
});
