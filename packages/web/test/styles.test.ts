import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

test("only Scroller scrolls, so every scrollbar looks the same", () => {
  const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");
  const scrollers = css.match(/overflow(-[a-z]+)?:[^;]*\b(auto|scroll)\b/g) ?? [];
  assert.deepEqual(scrollers, [], "wrap the content in <Scroller> instead");
});
