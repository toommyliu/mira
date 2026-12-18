import assert from "node:assert/strict";
import { globSync, readFileSync } from "node:fs";
import { test } from "node:test";

test("GitHub downloads go through the shared client", () => {
  const src = new URL("../src/", import.meta.url);
  for (const file of globSync("**/*.rs", { cwd: src })) {
    if (file === "packages/github.rs") continue;
    const source = readFileSync(new URL(file, src), "utf8");
    if (!source.includes("reqwest")) continue;
    assert.doesNotMatch(
      source,
      /(?:api|codeload)\.github\.com|githubusercontent\.com|\/releases\/download\/|CARGO_PKG_REPOSITORY/,
      file,
    );
  }
});
