import assert from "node:assert/strict";
import { test } from "node:test";

import * as Schema from "effect/Schema";

import { type Fleet, PresetId } from "../src/api.ts";
import {
  type Draft,
  added,
  draftOf,
  hydrated,
  ordered,
  picked,
  presetsFor,
  pruneMissing,
  reasonOf,
  removed,
  scriptIds,
  wire,
  withPreset,
  withScript,
} from "../src/setup-draft.ts";
import { account, entry, fleet, only, setup, step } from "./fixtures.ts";

const preset = (id: string, name: string) => ({ id: Schema.decodeSync(PresetId)(id), name });

const HUNT = entry("hunt", { name: "Hunt Ultra", presets: [preset("engineer", "Engineer")] });
const FARM = entry("farm", { name: "Farm gold" });
const LIBRARY = [HUNT, FARM];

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

const scripts = (draft: Draft) => draft.steps.map(({ pick }) => pick.name);

test("a saved setup opens with its steps and its accounts in account order", () => {
  const draft = open(daily(true));
  assert.equal(reasonOf(draft), null);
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
  const blank = draftOf(daily(true), null);
  assert.equal(reasonOf(blank), "Name the setup");
  const named = { ...blank, name: " Farm " };
  assert.equal(reasonOf(named), null);
  assert.deepEqual(wire(named), {
    name: "Farm",
    steps: [],
    members: [],
    launch: { grid: false, newWindow: false },
  });
});

test("scripts the library hadn't scanned yet fill in once their IDs arrive", () => {
  const opened = open(daily(false));
  assert.equal(reasonOf(opened), "Replace missing scripts before saving");

  const edited = {
    ...picked(ordered(opened, ["1", "0", "2"]), stepAt(opened, 2).key, (pick) =>
      withScript(pick, FARM),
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

test("a script added after removing a missing one stays itself when IDs arrive", () => {
  const opened = open(daily(false));
  const replaced = added(removed(opened, stepAt(opened, 2).key), FARM);
  assert.deepEqual(scripts(hydrated(replaced, open(daily(true)))), [
    "Hunt Ultra",
    "Farm gold",
    "Farm gold",
  ]);
});

test("an added script goes last with no preset and can be removed again", () => {
  const opened = open(daily(true));
  const draft = added(opened, HUNT);
  assert.equal(reasonOf(draft), null);
  assert.deepEqual(wire(draft).steps.at(-1), { scriptId: "hunt", presetId: null });
  assert.deepEqual(wire(removed(draft, stepAt(draft, 3).key)), wire(opened));
});

test("reordering keeps each script's preset", () => {
  const draft = ordered(open(daily(true)), ["1", "2", "0"]);
  assert.deepEqual(wire(draft).steps, [
    { scriptId: "farm", presetId: null },
    { scriptId: "hunt", presetId: null },
    { scriptId: "hunt", presetId: "engineer" },
  ]);
});

test("a step offers its script's presets, or its saved one until the library loads", () => {
  const { pick } = stepAt(open(daily(true)), 0);
  assert.deepEqual(presetsFor(pick, LIBRARY), HUNT.presets);
  assert.deepEqual(presetsFor(pick, []), [preset("engineer", "Engineer")]);
  assert.deepEqual(presetsFor(withScript(pick, FARM), LIBRARY), []);
  assert.deepEqual(presetsFor(stepAt(open(daily(false)), 0).pick, LIBRARY), []);
});

test("a step keeps its preset until another preset or script is chosen", () => {
  const draft = open(daily(true));
  const { key, pick } = stepAt(draft, 0);
  const presetAfter = (change: (current: typeof pick) => typeof pick) =>
    wire(picked(draft, key, change)).steps[0]?.presetId;
  assert.equal(
    presetAfter((current) => withScript(current, HUNT)),
    "engineer",
  );
  assert.equal(
    presetAfter((current) => withScript(current, FARM)),
    null,
  );
  assert.equal(
    presetAfter((current) => withPreset(current, preset("solo", "Solo"))),
    "solo",
  );
  assert.equal(
    presetAfter((current) => withPreset(current, null)),
    null,
  );
});

test("pruning against a refreshed library marks removed scripts stale so hydration never reverts edits", () => {
  const edited = {
    ...picked(open(daily(true)), stepAt(open(daily(true)), 0).key, (pick) =>
      withScript(pick, FARM),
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

test("a stale step recovers with its preset when its script is listed again", () => {
  const opened = open(daily(true));
  const pruned = pruneMissing(opened, [FARM]);
  assert.equal(reasonOf(pruned), "Replace missing scripts before saving");
  const back = pruneMissing(pruned, [entry("hunt", { name: "Hunt Ultra 2" }), FARM]);
  assert.equal(reasonOf(back), null);
  assert.deepEqual(wire(back), wire(opened));
  assert.deepEqual(scripts(back), ["Hunt Ultra 2", "Farm gold", "Hunt Ultra 2"]);
});

test("steps follow a script's new ID unless they were given another script", () => {
  const opened = open(daily(true));
  const edited = picked(
    picked(opened, stepAt(opened, 2).key, (pick) => withScript(pick, FARM)),
    stepAt(opened, 0).key,
    (pick) => withPreset(pick, preset("solo", "Solo")),
  );
  const updated = open(
    fleet({
      accounts: [account("ana")],
      setups: [
        setup({
          steps: [
            step("hunt-v2", "Hunt Ultra 2", engineer),
            step("farm", "Farm gold"),
            step("hunt-v2", "Hunt Ultra 2"),
          ],
        }),
      ],
    }),
  );
  for (const current of [edited, pruneMissing(edited, [FARM])]) {
    const draft = hydrated(current, updated, scriptIds(opened));
    assert.deepEqual(scripts(draft), ["Hunt Ultra 2", "Farm gold", "Farm gold"]);
    assert.deepEqual(wire(draft).steps, [
      { scriptId: "hunt-v2", presetId: "solo" },
      { scriptId: "farm", presetId: null },
      { scriptId: "farm", presetId: null },
    ]);
    assert.equal(hydrated(draft, updated, scriptIds(updated)), draft);
  }
});
