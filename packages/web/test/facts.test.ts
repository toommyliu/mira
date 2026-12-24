import assert from "node:assert/strict";
import { test } from "node:test";

import { lastRun, sidebarLabel, sidebarLine } from "../src/facts.ts";
import { account, fleet, only, setup } from "./fixtures.ts";

const START = 1_000_000;
const NOW = START + 75 * 60_000;

const ended = (phase: string) => ({
  script: {
    id: "hunt",
    name: "Hunt",
    path: "scripts/hunt.ts",
    phase,
    activity: null,
    since: START,
  },
});

function shown(over: Record<string, unknown>) {
  const row = only(fleet({ accounts: [account("ana", over)] }).accounts);
  const { script, detail } = sidebarLine(row, NOW);
  return [sidebarLabel(row, NOW), script, detail];
}

test("a sidebar row says its status, how long for, its script and what it's doing", () => {
  const running = { ...ended("running").script, activity: "18/50 Bone Dust" };
  assert.deepEqual(shown({ script: running }), ["Running 1h 15m", "Hunt", "18/50 Bone Dust"]);
  assert.deepEqual(shown({ status: "idle", statusLabel: "Done", ...ended("finished") }), [
    "Done 1h ago",
    "Hunt",
    null,
  ]);
  assert.deepEqual(shown({ status: "idle", statusLabel: "Online", script: null }), [
    "Online",
    "No script",
    null,
  ]);
});

test("a row that needs you gives the reason instead of a time", () => {
  const needs = { status: "needsYou", statusLabel: "Needs you" };
  const scriptError = { kind: "scriptError", label: "Script error" };
  assert.deepEqual(shown({ ...needs, ...ended("failed"), blocker: scriptError }), [
    "Needs you",
    "Hunt",
    "Script error",
  ]);
  const dialog = {
    kind: "dialog",
    label: "Script prompt",
    dialogId: 1,
    request: { op: "alert", message: "Buy ten?", title: null },
  };
  assert.deepEqual(shown({ ...needs, ...ended("needsInput"), blocker: dialog }), [
    "Needs you",
    "Hunt",
    "Buy ten?",
  ]);
  const chooseServer = { kind: "chooseServer", label: "Choose server" };
  assert.deepEqual(
    shown({ ...needs, login: "chooseServer", script: null, blocker: chooseServer }),
    ["Needs you", null, "Choose server"],
  );
});

test("a closed row says how its last script ended", () => {
  const closed = { presence: "closed", status: null, statusLabel: "Not open", login: "offline" };
  const line = (over: object) => shown({ ...closed, ...over });
  assert.deepEqual(line(ended("finished")), ["Not open", null, "Hunt finished 1h ago"]);
  assert.deepEqual(line(ended("stopped")), ["Not open", null, "Hunt stopped 1h ago"]);
  assert.deepEqual(line(ended("failed")), ["Not open", null, "Hunt failed 1h ago"]);
  assert.deepEqual(line({ script: null }), ["Not open", null, null]);
});

test("a logged-out row leaves out how long ago its script finished", () => {
  const loggedOut = { status: "idle", statusLabel: "Not logged in", login: "loggedOut" };
  assert.deepEqual(shown({ ...loggedOut, ...ended("finished") }), ["Not logged in", "Hunt", null]);
});

test("says a scheduled run had no accounts to start", () => {
  const trigger = { kind: "reset", days: ["Mon"] };
  const last = { at: "2026-12-21T09:00:00Z", result: "noMembers" };
  const { planned } = only(
    fleet({ setups: [setup({ planned: { trigger, last, next: null } })] }).setups,
  );
  if (planned === null) throw new Error("fixture has a schedule");
  const shown = lastRun(planned, NOW);
  assert.match(shown?.text ?? "", /^Last run: No accounts /);
  assert.equal(shown?.tone, "danger");
});
