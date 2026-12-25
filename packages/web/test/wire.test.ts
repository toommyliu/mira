import assert from "node:assert/strict";
import { test } from "node:test";

import { decodeLog } from "../src/api.ts";
import lines from "./fixtures/log.json" with { type: "json" };

test("the dashboard keeps the entire log page and the separate close event", () => {
  for (const body of [{ reset: 1, gap: true, lines }, { repeat: lines[0] }, { closed: true }]) {
    const decoded = decodeLog(JSON.stringify(body));
    assert.equal(decoded._tag, "Success");
    assert.deepEqual(decoded.value, body);
  }
});
