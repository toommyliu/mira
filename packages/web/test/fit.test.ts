import assert from "node:assert/strict";
import { test } from "node:test";

import { fitCount } from "../src/fit.ts";

const row = { gap: 10, fixed: 100, more: 50, widths: [40, 40, 40] };

test("every pill shows when they fit exactly, with no room kept for the menu", () => {
  assert.equal(fitCount({ ...row, room: 250 }), 3);
});

test("once one pill doesn't fit, the menu's width comes out of the row", () => {
  assert.equal(fitCount({ ...row, room: 249 }), 1);
  assert.equal(fitCount({ ...row, room: 260, widths: [40, 40, 40, 40] }), 2);
});

test("a row too narrow for any pill puts them all in the menu", () => {
  assert.equal(fitCount({ ...row, room: 120 }), 0);
});
