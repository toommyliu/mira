import assert from "node:assert/strict";
import { test } from "node:test";

import { folders } from "../src/library.ts";
import { entry } from "./fixtures.ts";

test("scripts in a folder are listed together after the ones outside any folder", () => {
  const sections = folders([
    entry("void", { name: "Void Aura", folder: "farming" }),
    entry("daily", { name: "Daily 1", folder: "dailies" }),
    entry("hunt", { name: "Hunt Ultra" }),
    entry("awe", { name: "Blade of Awe", folder: "farming" }),
  ]);
  assert.deepEqual(
    sections.map(({ folder, entries }) => [folder, entries.map(({ name }) => name)]),
    [
      [null, ["Hunt Ultra"]],
      ["farming", ["Void Aura", "Blade of Awe"]],
      ["dailies", ["Daily 1"]],
    ],
  );
});
