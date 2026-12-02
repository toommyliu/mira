import assert from "node:assert/strict";
import { test } from "node:test";

import { plan } from "../build-versions.ts";

test("the newest release is served at the root and older ones under their tag", () => {
  const targets = plan([
    { tag: "v0.2.0", ref: "v0.2.0" },
    { tag: "v0.10.0", ref: "abc123" },
    { tag: "v0.9.1", ref: "v0.9.1" },
  ]);
  assert.deepEqual(
    targets.map(({ label, base, ref }) => [label, base, ref]),
    [
      ["Nightly", "/nightly/", null],
      ["v0.10.0", "/", "abc123"],
      ["v0.9.1", "/v0.9.1/", "v0.9.1"],
      ["v0.2.0", "/v0.2.0/", "v0.2.0"],
    ],
  );
});
