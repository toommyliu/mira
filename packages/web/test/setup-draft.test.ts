import assert from "node:assert/strict";
import { test } from "node:test";

import * as Schema from "effect/Schema";

import { type Fleet, PresetId } from "../src/api.ts";
import {
  type Draft,
  added,
  draftOf,
  hydrated,
  moved,
  picked,
  presetOptions,
  pruneMissing,
  reasonOf,
  removed,
  toggled,
  unlisted,
  wire,
  withPreset,
  withScript,
} from "../src/setup-draft.ts";
import { account, entry, fleet, only, setup, step } from "./fixtures.ts";

const preset = (id: string, name: string) => ({ id: Schema.decodeSync(PresetId)(id), name });

const LIBRARY = [
  entry("hunt", { name: "Hunt Ultra", presets: [preset("engineer", "Engineer")] }),
  entry("farm", { name: "Farm gold" }),
];

const engineer = { presetId: "engineer", presetName: "Engineer" };

function daily(scanned: boolean): Fleet {
  return fleet({
    accounts: [account("ana"), account("bo"), account("cy")],
    setups: [
      setup({
        steps: [
          step(scanned ? "hunt" : null, "Hunt Ultra", engineer),
          step("farm", "Farm gold"),
          step(scanned ? "hunt" : null, "Hunt Ultra"),
        ],
        members: ["cy", "ana"],
      }),
    ],
  });
}

const open = (current: Fleet) => draftOf(current, only(current.setups).id);

const stepAt = (draft: Draft, at: number) => {
  const found = draft.steps[at];
  if (found === undefined) throw new Error(`no step ${at}`);
  return found;
};

const scripts = (draft: Draft) => draft.steps.map(({ pick }) => ("name" in pick ? pick.name : ""));

test("a saved setup opens with its steps and its accounts in account order", () => {
  const draft = open(daily(true));
  assert.equal(reasonOf(draft), null);
  assert.deepEqual(
    draft.rows.map((row) => [row.name, row.on]),
    [
      ["ana", true],
      ["bo", false],
      ["cy", true],
    ],
  );
  assert.deepEqual(wire(draft), {
    name: "Daily",
    steps: [
      { scriptId: "hunt", presetId: "engineer" },
      { scriptId: "farm", presetId: null },
      { scriptId: "hunt", presetId: null },
    ],
    members: ["ana", "cy"],
    launch: { grid: false, newWindow: false },
  });
});

test("a new setup starts empty and needs only a name", () => {
  const current = daily(true);
  const blank = draftOf(current, null);
  assert.equal(reasonOf(blank), "Name the setup");
  const named = { ...blank, name: " Farm " };
  assert.equal(reasonOf(named), null);
  assert.deepEqual(wire(named).members, []);
  const draft = toggled(named, only(current.accounts.slice(1, 2)).id, true);
  assert.deepEqual(wire(draft), {
    name: "Farm",
    steps: [],
    members: ["bo"],
    launch: { grid: false, newWindow: false },
  });
});

test("scripts the library hadn't scanned yet fill in once their IDs arrive", () => {
  const opened = open(daily(false));
  assert.equal(reasonOf(opened), "Replace missing scripts before saving");

  const edited = {
    ...picked(moved(opened, stepAt(opened, 0).key, 1), stepAt(opened, 2).key, (pick) =>
      withScript(pick, LIBRARY, "farm"),
    ),
    name: "Daily runs",
  };
  const fresh = open(daily(true));
  const draft = hydrated(edited, fresh);
  assert.equal(reasonOf(draft), null);
  assert.equal(draft.name, "Daily runs");
  assert.deepEqual(wire(draft).steps, [
    { scriptId: "farm", presetId: null },
    { scriptId: "hunt", presetId: "engineer" },
    { scriptId: "farm", presetId: null },
  ]);
  assert.equal(hydrated(draft, fresh), draft);
});

test("a step added after removing a missing one stays blank when IDs arrive", () => {
  const opened = open(daily(false));
  const replaced = added(removed(opened, stepAt(opened, 2).key));
  assert.deepEqual(scripts(hydrated(replaced, open(daily(true)))), ["Hunt Ultra", "Farm gold", ""]);
});

test("every added step needs a script before the setup can be saved", () => {
  const opened = open(daily(true));
  const draft = added(opened);
  assert.equal(reasonOf(draft), "Choose a script for every step");
  const { key } = stepAt(draft, 3);
  const chosen = picked(draft, key, (pick) => withScript(pick, LIBRARY, "farm"));
  assert.equal(reasonOf(chosen), null);
  assert.deepEqual(scripts(chosen), ["Hunt Ultra", "Farm gold", "Hunt Ultra", "Farm gold"]);
  assert.deepEqual(wire(removed(draft, key)), wire(opened));
});

test("moves stay within the list and removing a step keeps the others", () => {
  const draft = open(daily(true));
  const { key } = stepAt(draft, 1);
  assert.deepEqual(scripts(moved(draft, key, -1)), ["Farm gold", "Hunt Ultra", "Hunt Ultra"]);
  assert.deepEqual(scripts(moved(draft, key, 1)), ["Hunt Ultra", "Hunt Ultra", "Farm gold"]);
  assert.equal(moved(draft, stepAt(draft, 0).key, -1), draft);
  assert.equal(moved(draft, stepAt(draft, 2).key, 1), draft);
  assert.deepEqual(scripts(removed(draft, key)), ["Hunt Ultra", "Hunt Ultra"]);
});

test("a step keeps offering the script it uses until the library lists it", () => {
  assert.deepEqual(unlisted(stepAt(open(daily(false)), 0).pick, []), [
    { value: "missing", label: "Hunt Ultra · missing" },
  ]);
  const { pick } = stepAt(open(daily(true)), 0);
  assert.deepEqual(unlisted(pick, [entry("farm")]), [{ value: "hunt", label: "Hunt Ultra" }]);
  assert.deepEqual(unlisted(pick, LIBRARY), []);
  assert.deepEqual(unlisted({ kind: "none" }, []), []);
});

test("a step keeps its preset until another preset or script is chosen", () => {
  const { pick } = stepAt(open(daily(true)), 0);
  const saved = { value: "", label: "Current inputs" };
  assert.deepEqual(presetOptions(pick, LIBRARY), [saved, { value: "engineer", label: "Engineer" }]);
  assert.equal(withScript(pick, LIBRARY, "hunt"), pick);
  assert.deepEqual(presetOptions(withScript(pick, LIBRARY, "farm"), LIBRARY), [saved]);

  const gone = fleet({
    setups: [setup({ steps: [step("hunt", "Hunt Ultra", { presetId: "old" })] })],
  });
  const missing = stepAt(open(gone), 0).pick;
  assert.deepEqual(presetOptions(missing, LIBRARY), [
    saved,
    { value: "old", label: "Missing preset" },
    { value: "engineer", label: "Engineer" },
  ]);
  assert.equal(withPreset(missing, LIBRARY, "old"), missing);

  const presetFor = (value: string) =>
    only(
      wire({
        ...open(gone),
        steps: [{ key: 0, pick: withPreset(missing, LIBRARY, value) }],
      }).steps,
    ).presetId;
  assert.equal(presetFor("engineer"), "engineer");
  assert.equal(presetFor(""), null);
});

test("pruning against a refreshed library marks removed scripts stale so hydration never reverts edits", () => {
  const edited = {
    ...picked(open(daily(true)), stepAt(open(daily(true)), 0).key, (pick) =>
      withScript(pick, LIBRARY, "farm"),
    ),
    name: "Edited",
  };
  const pruned = pruneMissing(edited, [entry("hunt", { name: "Hunt Ultra" })]);
  assert.equal(pruned.name, "Edited");
  assert.equal(reasonOf(pruned), "Replace missing scripts before saving");
  assert.deepEqual(
    pruned.steps.map((step) => step.pick.kind),
    ["stale", "stale", "script"],
  );
  assert.equal(hydrated(pruned, open(daily(true))), pruned);
  assert.equal(pruneMissing(edited, LIBRARY), edited);
});
