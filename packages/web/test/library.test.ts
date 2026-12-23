import assert from "node:assert/strict";
import { test } from "node:test";

import { scriptOptions } from "../src/library.ts";
import { entry } from "./fixtures.ts";

test("scripts in a folder are offered together under its name", () => {
  const options = scriptOptions([
    entry("hunt", { name: "Hunt Ultra" }),
    entry("void", { name: "Void Aura", folder: "farming" }),
    entry("daily", { name: "Daily 1", folder: "dailies" }),
    entry("awe", { name: "Blade of Awe", folder: "farming" }),
  ]);
  assert.deepEqual(options, [
    { value: "hunt", label: "Hunt Ultra" },
    {
      type: "group",
      label: "farming",
      items: [
        { value: "void", label: "Void Aura" },
        { value: "awe", label: "Blade of Awe" },
      ],
    },
    { type: "group", label: "dailies", items: [{ value: "daily", label: "Daily 1" }] },
  ]);
});
