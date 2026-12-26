import assert from "node:assert/strict";
import { test } from "node:test";

import { cardPath } from "../src/scripts/card-path.ts";

const point = (clientX: number, clientY: number) => ({ clientX, clientY });

test("a diagonal move to either end of a definition card survives small pointer jitter", () => {
  const below = cardPath(point(80, 80), { top: 100, bottom: 200, left: 40, right: 400 });
  assert.ok(below(point(180, 88)));
  assert.ok(below(point(182, 88)));
  assert.ok(below(point(380, 99)));

  const above = cardPath(point(300, 220), { top: 100, bottom: 200, left: 40, right: 400 });
  assert.ok(above(point(200, 210)));
  assert.ok(above(point(60, 201)));
});

test("moving along the links or turning back releases the card", () => {
  const toward = cardPath(point(80, 80), { top: 100, bottom: 200, left: 40, right: 400 });
  assert.equal(toward(point(110, 80)), false);
  assert.equal(toward(point(150, 82)), false);
  assert.ok(toward(point(160, 92)));
  assert.equal(toward(point(120, 85)), false);
});
