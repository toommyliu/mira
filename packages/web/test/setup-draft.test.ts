import assert from "node:assert/strict";
import { test } from "node:test";

import type { Fleet } from "../src/api.ts";
import { draftOf, hydrated, moved, reasonOf, toggled, unlisted, wire } from "../src/setup-draft.ts";
import { account, entry, fleet, only } from "./fixtures.ts";

const assignment = (scriptId: string | null, name: string, presetId: string | null) => ({
  scriptId,
  name,
  presetId,
  presetName: null,
});

function daily(scanned: boolean): Fleet {
  return fleet({
    accounts: [account("ana"), account("bo"), account("cy")],
    setups: [
      {
        id: 2,
        name: "Daily",
        script: assignment(scanned ? "hunt" : null, "Hunt Ultra", "engineer"),
        summary: null,
        members: [
          {
            accountId: "ana",
            done: false,
            assignment: assignment(scanned ? "farm" : null, "Farm", null),
          },
          { accountId: "bo", done: false, assignment: null },
        ],
        launch: { grid: false, newWindow: false },
        running: 0,
        waiting: 0,
        done: 0,
        needsYou: 0,
        failed: 0,
        started: null,
        finished: null,
        elapsedMs: null,
        primary: "continue",
        startOver: false,
        revision: null,
        planned: null,
      },
    ],
  });
}

const setupId = (current: Fleet) => only(current.setups).id;

test("scripts the library hadn't scanned yet fill in once their IDs arrive", () => {
  const before = daily(false);
  const opened = { ...draftOf(before, setupId(before)), name: "Daily runs" };
  assert.equal(reasonOf(opened), "Choose a default script");

  const after = daily(true);
  const draft = hydrated(opened, draftOf(after, setupId(after)));
  assert.equal(reasonOf(draft), null);
  assert.deepEqual(wire(draft), {
    name: "Daily runs",
    scriptId: "hunt",
    presetId: "engineer",
    members: [
      { accountId: "ana", assignment: { scriptId: "farm", presetId: null } },
      { accountId: "bo", assignment: null },
    ],
    launch: { grid: false, newWindow: false },
  });
  assert.equal(hydrated(draft, draftOf(after, setupId(after))), draft);
});

test("added accounts join the end of the setup and moves stay among its accounts", () => {
  const current = daily(true);
  const ana = only(current.accounts.filter((each) => each.id === "ana")).id;
  const cy = only(current.accounts.filter((each) => each.id === "cy")).id;
  const order = (draft: ReturnType<typeof draftOf>) =>
    draft.rows.map((row) => `${row.accountId}${row.on ? "" : " (off)"}`);

  const start = draftOf(current, setupId(current));
  const added = toggled(start, cy, true);
  assert.deepEqual(order(added), ["ana", "bo", "cy"]);
  assert.deepEqual(order(moved(added, cy, -1)), ["ana", "cy", "bo"]);

  const removed = toggled(added, ana, false);
  assert.deepEqual(order(removed), ["bo", "cy", "ana (off)"]);
  assert.equal(moved(removed, cy, 1), removed);
  assert.equal(moved(removed, ana, -1), removed);
});

test("a setup keeps offering the script it uses until the library lists it", () => {
  const before = daily(false);
  assert.deepEqual(unlisted(draftOf(before, setupId(before)).script, []), [
    { value: "missing", label: "Hunt Ultra · missing" },
  ]);

  const after = daily(true);
  const { script } = draftOf(after, setupId(after));
  assert.deepEqual(unlisted(script, [entry("farm")]), [{ value: "hunt", label: "Hunt Ultra" }]);
  assert.deepEqual(unlisted(script, [entry("farm"), entry("hunt")]), []);
  assert.deepEqual(unlisted({ kind: "none" }, []), []);
});
