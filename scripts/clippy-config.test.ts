import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const bans = (file: string) =>
  readFileSync(new URL(file, import.meta.url), "utf8")
    .split("\n")
    .filter((line) => line.trimStart().startsWith("{ path"))
    .map((line) => {
      const method = line.match(/^\s*\{ path = "([^"]+)", reason = ".+" \},$/)?.[1];
      assert.ok(method, `Invalid method ban in ${file}: ${line}`);
      return method;
    });

test("crates/ui bans everything the workspace bans", () => {
  const ui = new Set(bans("../crates/ui/clippy.toml"));
  assert.deepEqual(
    bans("../clippy.toml").filter((ban) => !ui.has(ban)),
    [],
  );
});
