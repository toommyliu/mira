import assert from "node:assert/strict";
import { test } from "node:test";

import type { Day } from "../src/api.ts";
import {
  knownZone,
  lastRun,
  nextRun,
  refreshMove,
  refreshTime,
  scheduleText,
  serverMidnight,
  sidebarDisplay,
  tabRow,
} from "../src/facts.ts";
import { account, fleet, only, setup } from "./fixtures.ts";

const START = 1_000_000;
const NOW = START + 75 * 60_000;

function project(tabRows: unknown, tabHeight: "fit" | "same", over: Record<string, unknown> = {}) {
  const current = fleet({
    display: { tabRows, tabHeight },
    accounts: [
      account("ana", {
        script: {
          id: "hunt",
          name: "Hunt",
          path: "scripts/hunt.ts",
          phase: "running",
          activity: null,
          since: START,
        },
        ...over,
      }),
    ],
  });
  const layout = tabRow(current.display, only(current.accounts), NOW);
  return {
    name: layout.name.map((shown) => shown.text),
    lines: layout.lines.map((line) => ({
      start: line.start.map((shown) => shown.text),
      end: line.end?.text ?? null,
    })),
  };
}

test("puts the last configured fact of a line at the end", () => {
  const layout = project(
    [
      ["status", "name"],
      ["script", "second"],
      ["server", "second"],
      ["time", "second"],
      ["queue", "third"],
    ],
    "fit",
    {
      queue: {
        paused: false,
        waiting: [{ id: 1, index: 2, scriptId: "farm", name: "Farm" }],
      },
    },
  );
  assert.deepEqual(layout, {
    name: ["Running"],
    lines: [
      { start: ["Hunt", "Artix"], end: "1h 15m" },
      { start: ["1 queued"], end: null },
    ],
  });
});

test("fit drops a line with nothing to show and same keeps it blank", () => {
  const rows = [
    ["script", "second"],
    ["queue", "third"],
  ];
  assert.deepEqual(project(rows, "fit").lines, [{ start: ["Hunt"], end: null }]);
  assert.deepEqual(project(rows, "same").lines, [
    { start: ["Hunt"], end: null },
    { start: [], end: null },
  ]);
});

test("same height drops the activity line until an open account has activity", () => {
  const rows = [
    ["script", "second"],
    ["activity", "third"],
  ];
  const lines = (tabHeight: "fit" | "same", activity: string | null) => {
    const script = {
      id: "hunt",
      name: "Hunt",
      path: "scripts/hunt.ts",
      phase: "running",
      activity,
      since: START,
    };
    const current = fleet({
      display: { tabRows: rows, tabHeight },
      accounts: [account("ana", { script })],
    });
    const row = only(current.accounts);
    return tabRow(sidebarDisplay(current.display, [row]), row, NOW).lines.length;
  };
  assert.equal(lines("same", null), 1);
  assert.equal(lines("same", "Killing"), 2);
  assert.equal(lines("fit", "Killing"), 2);
});

test("hides the script and its time until the account is online", () => {
  const rows = [
    ["script", "second"],
    ["time", "second"],
  ];
  assert.deepEqual(project(rows, "fit", { login: "loggingIn" }).lines, []);
});

test("shows how long ago a finished script ended", () => {
  const layout = project([["time", "second"]], "fit", {
    script: {
      id: "hunt",
      name: "Hunt",
      path: "scripts/hunt.ts",
      phase: "finished",
      activity: null,
      since: START,
    },
  });
  assert.deepEqual(layout.lines, [{ start: ["1h ago"], end: null }]);
});

test("says a scheduled run had no accounts to start", () => {
  const trigger = { at: "21:05:00", days: ["Mon"] };
  const last = { at: "2026-12-21T09:00:00Z", result: "noMembers" };
  const { planned } = only(
    fleet({ setups: [setup({ planned: { trigger, last, next: null } })] }).setups,
  );
  if (planned === null) throw new Error("fixture has a schedule");
  const shown = lastRun(planned, NOW, undefined);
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
    const trigger = { at: "21:05:00", days: ["Mon"] };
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
  const dailies = (refresh: string) => ({ refresh, start: refresh, moves: null });
  assert.equal(refreshTime(dailies("21:00:00"), winter, "America/Los_Angeles"), "9:00 PM PST");
  assert.equal(refreshTime(dailies("12:00:00"), summer, "Asia/Manila"), "12:00 PM GMT+8");
  assert.equal(serverMidnight(winter), "12:00 AM server time (EST)");
  assert.equal(serverMidnight(summer), "12:00 AM server time (EDT)");
});

test("says when the refresh moves, on that date wherever the page is open", () => {
  assert.equal(refreshMove({ on: "2026-11-02", to: "13:00:00" }), "Moves to 1:00 PM on Nov 2");
});

test("a time zone the browser doesn't know falls back to the browser's own", () => {
  assert.equal(knownZone("Mars/Olympus_Mons"), undefined);
  assert.equal(knownZone(null), undefined);
});
