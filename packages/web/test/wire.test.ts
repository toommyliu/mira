import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { Equals, Simplify } from "effect/Types";

import { generateWeb } from "../../../scripts/gen-web.ts";
import {
  decodeLog,
  decodeSnapshot,
  scripts,
  type Listed,
  type LogEvent,
  type Session,
  type SetupOrder,
  type Snapshot,
} from "../src/api.ts";
import type commands from "./fixtures/commands.json";
import lines from "./fixtures/log.json" with { type: "json" };
import snapshot from "./fixtures/snapshot.json" with { type: "json" };
import type * as Wire from "./wire.generated.ts";

test("the web contract matches the Rust wire types", async () => {
  const checked = readFileSync(new URL("./wire.generated.ts", import.meta.url), "utf8");
  assert.equal(
    checked,
    await generateWeb(),
    "Run node scripts/gen-web.ts from the repository root",
  );
});

test("the dashboard keeps the entire log page and the separate close event", () => {
  for (const body of [{ reset: 1, gap: true, lines }, { repeat: lines[0] }, { closed: true }]) {
    const decoded = decodeLog(JSON.stringify(body));
    assert.equal(decoded._tag, "Success");
    assert.deepEqual(decoded.value, body);
  }
});

test("the dashboard refuses an unknown API version or login state", () => {
  const [tab] = snapshot.tabs;
  assert.ok(tab);
  for (const change of [{ api: snapshot.api + 1 }, { tabs: [{ ...tab, login: "unknown" }] }]) {
    assert.equal(decodeSnapshot(JSON.stringify({ ...snapshot, ...change }))._tag, "Failure");
  }
});

test("the dashboard reads the script catalog with and without source details", async (t) => {
  const catalog = {
    scripts: [
      { id: "hunt", name: "hunt.ts" },
      { id: "daily", name: "daily.ts", folder: "quests", source: "added" },
    ],
  } satisfies Wire.Catalog;
  t.mock.method(globalThis, "fetch", async () => Response.json(catalog));
  assert.deepEqual(await scripts("token"), { kind: "listed", ...catalog });
});

type Expect<T extends true> = T;
type Widen<T> = T extends string ? string : T extends number ? number : T;
type Payload<T> = {
  readonly [K in keyof T]: K extends "api" | "login" ? Widen<T[K]> : Payload<T[K]>;
};

type Request<Basic, Full> = Simplify<
  Readonly<Basic> & {
    readonly [K in Exclude<keyof Full, keyof Basic>]?: Full[K] | null;
  }
>;

type Catalog = Extract<Listed, { kind: "listed" }>;
type Conflicts = NonNullable<Extract<SetupOrder, { action: "start" }>["conflicts"]>;
type Tabs = typeof commands.tabs;
type Setups = typeof commands.setups;
type Replace = Omit<Setups["replace"]["body"], "conflicts"> & { conflicts: Conflicts };

export type WebContract = [
  Expect<Equals<Wire.Snapshot, Payload<typeof Snapshot.Encoded>>>,
  Expect<Equals<Wire.LogEvent, Omit<typeof LogEvent.Encoded, "closed">>>,
  Expect<Equals<Wire.Catalog, Readonly<Omit<Catalog, "kind">>>>,
  Expect<Equals<Wire.Paired, Session>>,
  Expect<Equals<Wire.Pairing, Readonly<typeof commands.pair.body>>>,
  Expect<Equals<Wire.Expected, Request<Tabs["stop"]["body"], Tabs["run"]["body"]>>>,
  Expect<Equals<Wire.SetupOrder, Request<Setups["start"]["body"], Replace>>>,
  Expect<Equals<Wire.Problem, Payload<typeof commands.tabReplies.script.body>>>,
  Expect<Equals<Wire.Conflicting, Payload<typeof commands.setupReplies.conflicts.body>>>,
];
