import assert from "node:assert/strict";
import { test } from "node:test";

import type { InputField } from "../src/api.ts";
import { cleanValues, firstInvalid, invalid, missingForm } from "../src/values.ts";

const base = (key: string, label: string) => ({ key, label, group: null, description: null });

const map: InputField = { ...base("map", "Map"), kind: "text", required: true, default: "" };
const kills: InputField = {
  ...base("kills", "Kills"),
  kind: "number",
  integer: true,
  min: 1,
  max: null,
  default: null,
};
const role: InputField = {
  ...base("class", "Class"),
  kind: "select",
  options: ["Warrior", "Mage"],
  default: null,
};
const targets: InputField = {
  ...base("targets", "Targets"),
  kind: "multiText",
  required: false,
  default: [],
};

test("asks only for missing inputs and runs with the saved ones too", () => {
  const form = missingForm([map, kills, role], { map: "battleon" }, {});
  assert.deepEqual(
    form.shown.map((field) => field.key),
    ["kills", "class"],
  );
  assert.equal(firstInvalid(form.fields, form.start), "Enter a number for Kills");

  const filled = { ...form.start, kills: 5, class: "Mage" };
  assert.equal(firstInvalid(form.fields, filled), null);
  assert.deepEqual(cleanValues(form.fields, filled), {
    map: "battleon",
    kills: 5,
    class: "Mage",
  });
});

test("rejects every value Mira would refuse", () => {
  assert.equal(invalid(kills, null), "Enter a number for Kills");
  assert.equal(invalid(kills, undefined), "Enter a number for Kills");
  assert.equal(invalid(kills, Number.POSITIVE_INFINITY), "Enter a number for Kills");
  assert.equal(invalid(kills, 2.5), "Kills needs a whole number");
  assert.equal(invalid(kills, 0), "Kills needs 1 or more");
  assert.equal(invalid(kills, 3), null);

  assert.equal(invalid(role, null), "Choose Class");
  assert.equal(invalid(role, "Rogue"), "Choose Class");
  assert.equal(invalid(role, "Mage"), null);

  assert.equal(invalid(targets, [" Dage ", "", "Dage"]), "Remove the extra “Dage” from Targets");
  assert.equal(invalid(targets, ["Dage", "", "Nulgath"]), null);
});
