import assert from "node:assert/strict";
import { test } from "node:test";

import { nightlyBuilds, plan } from "../build-versions.ts";

test("commits since the newest release belong to the nightly that first shipped them", () => {
  const log = [
    "feat: not in a nightly yet (#9)\x1fHEAD -> main, origin/main",
    "fix: second build (#8)\x1ftag: v0.3.2-nightly.20261205.45",
    "perf: also second build (#7)\x1f",
    "feat: first build (#6)\x1forigin/feature, tag: v0.3.2-nightly.20261205.42",
    "perf: also first build\x1f",
  ].join("\n");
  assert.deepEqual(nightlyBuilds(log), [
    {
      version: "0.3.2-nightly.20261205.45",
      subjects: ["fix: second build (#8)", "perf: also second build (#7)"],
    },
    {
      version: "0.3.2-nightly.20261205.42",
      subjects: ["feat: first build (#6)", "perf: also first build"],
    },
  ]);
  assert.deepEqual(nightlyBuilds(""), []);
});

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
