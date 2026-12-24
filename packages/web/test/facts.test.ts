import assert from "node:assert/strict";
import { test } from "node:test";

import { lastRun, sidebarDisplay, tabRow } from "../src/facts.ts";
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
          path: "~/Mira/scripts/hunt.ts",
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
      path: "~/Mira/scripts/hunt.ts",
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
      path: "~/Mira/scripts/hunt.ts",
      phase: "finished",
      activity: null,
      since: START,
    },
  });
  assert.deepEqual(layout.lines, [{ start: ["1h ago"], end: null }]);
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
