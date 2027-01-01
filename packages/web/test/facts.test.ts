import assert from "node:assert/strict";
import { test } from "node:test";

import type { Day } from "../src/api.ts";
import {
  clock,
  exactClock,
  knownZone,
  lastRun,
  nextRun,
  refreshTime,
  scheduleText,
  scriptNote,
  serverMidnight,
  sidebarLabel,
  sidebarLine,
} from "../src/facts.ts";
import { account, fleet, only, setup } from "./fixtures.ts";

const START = 1_000_000;
const now = () => START + 75 * 60_000;

for (const [name, format] of Object.entries({ clock, exactClock })) {
  test(`${name} shares a formatter across log lines until the next batch`, async (t) => {
    const formatter = t.mock.method(Intl, "DateTimeFormat");
    assert.notEqual(format(0), format(1_000));
    assert.equal(formatter.mock.callCount(), 1);
    await Promise.resolve();
    format(2_000);
    assert.equal(formatter.mock.callCount(), 2);
  });
}

const ended = (phase: string, kind = "ended") => ({
  script: {
    id: "hunt",
    name: "Hunt",
    path: "scripts/hunt.ts",
    phase,
    activity: null,
    time: { kind, at: START },
  },
});

function shown(over: Record<string, unknown>, read = now) {
  const row = only(fleet({ accounts: [account("ana", over)] }).accounts);
  const { script, detail } = sidebarLine(row, read);
  return [sidebarLabel(row, read), script, detail];
}

test("only sidebar text with elapsed time reads the clock", (t) => {
  const read = t.mock.fn(now);
  shown({ status: "idle", ...ended("stopped") }, read);
  shown({ script: { ...ended("running").script, time: null } }, read);
  assert.equal(read.mock.callCount(), 0);
  shown(ended("running", "running"), read);
  assert.equal(read.mock.callCount(), 1);
  shown({ presence: "closed", status: "offline", ...ended("finished") }, read);
  assert.equal(read.mock.callCount(), 2);
});

test("a sidebar row says its status, how long for, its script and what the script reports", () => {
  const running = { ...ended("running", "running").script, activity: "18/50 Bone Dust" };
  assert.deepEqual(shown({ script: running }), ["Running 1h 15m", "Hunt", "18/50 Bone Dust"]);
  assert.deepEqual(shown({ status: "done", statusLabel: "Done", ...ended("finished") }), [
    "Done 1h ago",
    "Hunt",
    null,
  ]);
  const idle = { status: "idle", statusLabel: "Idle" };
  assert.deepEqual(shown({ ...idle, ...ended("stopped") }), ["Idle", "Hunt", null]);
  assert.deepEqual(shown({ ...idle, script: null }), ["Idle", "No script", null]);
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
  const closed = {
    presence: "closed",
    status: "offline",
    statusLabel: "Offline",
    login: "offline",
  };
  const line = (over: object) => shown({ ...closed, ...over });
  assert.deepEqual(line(ended("finished")), ["Offline", null, "Hunt finished 1h ago"]);
  assert.deepEqual(line(ended("stopped")), ["Offline", null, "Hunt stopped 1h ago"]);
  assert.deepEqual(line(ended("failed")), ["Offline", null, "Hunt failed 1h ago"]);
  assert.deepEqual(line({ script: { ...ended("stopped").script, time: null } }), [
    "Offline",
    null,
    "Hunt stopped",
  ]);
  assert.deepEqual(line({ script: null }), ["Offline", null, null]);
});

test("the account page says when a stopped script ended", () => {
  const idle = { status: "idle", statusLabel: "Idle", ...ended("stopped") };
  const row = only(fleet({ accounts: [account("ana", idle)] }).accounts);
  assert.equal(scriptNote(row, now), "stopped 1h ago");
});

test("a queue count takes the place of no script", () => {
  const starting = { status: "starting", statusLabel: "Starting", script: null };
  assert.deepEqual(shown(starting), ["Starting", "No script", null]);
  const queue = { paused: true, waiting: [{ id: 1, index: 0, scriptId: null, name: "Hunt" }] };
  assert.deepEqual(shown({ ...starting, queue }), ["Starting", "1 queued · paused", null]);
});

test("says a scheduled run had no accounts to start", () => {
  const trigger = { at: "21:02:00", days: ["Mon"] };
  const last = { at: "2026-12-21T09:00:00Z", label: "No accounts", started: false };
  const { planned } = only(
    fleet({ setups: [setup({ planned: { trigger, last, next: null } })] }).setups,
  );
  if (planned === null) throw new Error("fixture has a schedule");
  const shown = lastRun(planned, now(), undefined);
  assert.match(shown?.text ?? "", /^Last run: No accounts /);
  assert.equal(shown?.tone, "danger");
});

const days = (list: string) => list.split(" ") as Day[];

test("names a schedule's days in a few words", () => {
  const words = (list: string) => scheduleText({ at: "18:30:00", days: days(list) });
  assert.equal(words("Mon Tue Wed Thu Fri Sat Sun"), "Daily at 6:30 PM");
  assert.equal(words("Mon Tue Wed Thu Fri"), "Weekdays at 6:30 PM");
  assert.equal(words("Sat Sun"), "Weekends at 6:30 PM");
  assert.equal(words("Fri"), "Fridays at 6:30 PM");
  assert.equal(words("Tue Wed Thu"), "Tue to Thu at 6:30 PM");
  assert.equal(words("Mon Tue Wed Fri Sat Sun"), "Daily except Thu at 6:30 PM");
  assert.equal(words("Mon Wed Fri"), "Mon, Wed, Fri at 6:30 PM");
});

test("names the next run's day on the Mac's calendar, wherever the page is open", () => {
  const evening = Date.parse("2026-12-24T04:00:00Z");
  const next = (at: string, zone: string) => {
    const trigger = { at: "21:02:00", days: ["Mon"] };
    const { planned } = only(
      fleet({ setups: [setup({ planned: { trigger, last: null, next: { kind: "at", at } } })] })
        .setups,
    );
    if (planned === null) throw new Error("fixture has a schedule");
    return nextRun(planned, evening, knownZone(zone))?.text;
  };
  const pacific = "America/Los_Angeles";
  assert.equal(next("2026-12-24T05:02:00Z", pacific), "Next run today");
  assert.equal(next("2026-12-24T05:02:00Z", "America/New_York"), "Next run tomorrow");
  assert.equal(next("2026-12-25T05:02:00Z", pacific), "Next run tomorrow");
  assert.equal(next("2026-12-29T05:02:00Z", pacific), "Next run Monday");
  assert.equal(next("2026-12-31T05:02:00Z", pacific), "Next run Dec 30");
  assert.equal(next("2026-12-22T05:02:00Z", pacific), "Next run Dec 21");
});

test("names the zone dailies refresh in, summer and winter", () => {
  const winter = Date.parse("2026-12-24T04:00:00Z");
  const summer = Date.parse("2026-07-24T04:00:00Z");
  assert.equal(refreshTime("21:00", winter, "America/Los_Angeles"), "9:00 PM PST");
  assert.equal(refreshTime("12:00", summer, "Asia/Manila"), "12:00 PM GMT+8");
  assert.equal(serverMidnight(winter), "12:00 AM server time (EST)");
  assert.equal(serverMidnight(summer), "12:00 AM server time (EDT)");
});

test("a time zone the browser doesn't know falls back to the browser's own", () => {
  assert.equal(knownZone("Mars/Olympus_Mons"), undefined);
  assert.equal(knownZone(null), undefined);
});
