import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { Brand } from "effect/Brand";
import type { Equals } from "effect/Types";

import { generateWeb } from "../../../scripts/gen-web.ts";
import {
  API,
  decodeFleet,
  decodeLog,
  type Answered,
  type Created,
  type Fleet,
  type Hello,
  type Library,
  type LogEvent,
  type Paired,
  type Problem,
  type ScriptInputs,
  type ScriptPresets,
  type Servers,
  scripts,
} from "../src/api.ts";
import type {
  Answer,
  Order,
  RunInputs,
  SetupDraft,
  StartConflicts,
  Target,
} from "../src/commands.ts";
import type * as Wire from "../src/wire.generated.ts";
import { fleet, token } from "./fixtures.ts";
import lines from "./fixtures/log.json" with { type: "json" };
import row from "./fixtures/row.json" with { type: "json" };

test("the dashboard contract matches the Rust wire types", async () => {
  const checked = readFileSync(new URL("../src/wire.generated.ts", import.meta.url), "utf8");
  assert.equal(
    checked,
    await generateWeb(),
    "Run node scripts/gen-web.ts from the repository root",
  );
});

test("fleet decoding keeps the projected script and blocker and rejects unknown states", () => {
  const snapshot = fleet({ tabs: [row] });
  assert.deepEqual(snapshot.tabs, [row]);
  for (const change of [
    { api: API + 1 },
    { tabs: [{ ...row, login: "unknown" }] },
    { tabs: [{ ...row, tabId: 1.5 }] },
    { tabs: [{ ...row, script: { ...row.script, phase: "unknown" } }] },
  ]) {
    assert.equal(decodeFleet(JSON.stringify({ ...snapshot, ...change }))._tag, "Failure");
  }
});

test("the dashboard keeps the entire log page and the separate close event", () => {
  const repeat = { id: 1, at: 3000, repeats: 3 };
  for (const page of [{ reset: 1, gap: true, lines }, { repeat }, { closed: true }]) {
    const body = { tabId: 3, ...page };
    const decoded = decodeLog(JSON.stringify(body));
    assert.equal(decoded._tag, "Success");
    assert.deepEqual(decoded.value, body);
  }
});

test("the dashboard reads all catalog fields and tolerates an omitted presets revision", async (t) => {
  const entry = {
    id: "hunt",
    name: "hunt.ts",
    source: 0,
    folder: "quests",
    description: null,
    tags: ["daily"],
    kind: "typescript",
    presets: [{ id: "daily", name: "Daily" }],
    presetsRevision: 3,
  } satisfies Wire.Entry;
  const { presetsRevision: _, ...older } = entry;
  for (const item of [entry, older]) {
    const listing = {
      sources: [{ id: 0, name: "Scripts", kind: "folder" }],
      entries: [item],
    };
    t.mock.method(globalThis, "fetch", async () => Response.json(listing));
    assert.deepEqual(await scripts(token, null), {
      kind: "ok",
      value: { library: listing, etag: null, catalog: null },
    });
  }
});

type Expect<T extends true> = T;
type Shape<T> =
  T extends Brand<infer _>
    ? Brand.Unbranded<T>
    : T extends object
      ? { readonly [K in keyof T]: Shape<T[K]> }
      : T;
type Same<A, B> = Equals<Shape<A>, Shape<B>>;
type Keys<T> = T extends unknown ? keyof T : never;
type Actions<T extends { type: string }> = { [A in T as A["type"]]: Keys<A> };
type Kinds<T extends { kind: string }> = { [A in T as A["kind"]]: Keys<A> };

type Entry = (typeof Library.Encoded)["entries"][number];
type Catalog = Omit<typeof Library.Encoded, "entries"> & {
  entries: ReadonlyArray<Entry & Required<Pick<Entry, "presetsRevision">>>;
};
type CloseEvent = Extract<typeof LogEvent.Encoded, { closed: true }>;

export type WebContract = [
  Expect<Same<Wire.API, typeof API>>,
  Expect<Same<Wire.API, (typeof Fleet.Encoded)["api"]>>,
  Expect<Same<Wire.Fleet, Omit<typeof Fleet.Encoded, "api"> & { api: number }>>,
  Expect<Same<Wire.Hello, typeof Hello.Encoded>>,
  Expect<Same<Wire.LogEvent, Exclude<typeof LogEvent.Encoded, CloseEvent>>>,
  Expect<Same<Wire.Closed, Omit<CloseEvent, "closed"> & { closed: boolean }>>,
  Expect<Same<Wire.Library, Catalog>>,
  Expect<Same<Wire.ScriptPresets, typeof ScriptPresets.Encoded>>,
  Expect<Same<Wire.ScriptInputs, typeof ScriptInputs.Encoded>>,
  Expect<Same<Wire.Servers, typeof Servers.Encoded>>,
  Expect<Same<Wire.Paired, typeof Paired.Encoded>>,
  Expect<Same<Wire.Created, typeof Created.Encoded>>,
  Expect<Same<Wire.Answered, typeof Answered.Encoded>>,
  Expect<
    Same<Wire.Problem & Partial<Wire.Conflicting & Wire.ScheduleConflict>, typeof Problem.Encoded>
  >,
  Expect<Same<Wire.Conflicting & Wire.ScheduleConflict, Required<typeof Problem.Encoded>>>,
  Expect<Same<Actions<Wire.Action>, Actions<Order>>>,
  Expect<Same<Wire.Target, Target>>,
  Expect<Same<Kinds<Wire.Inputs>, Kinds<RunInputs>>>,
  Expect<Same<Kinds<Wire.Answer>, Kinds<Answer>>>,
  Expect<Same<Wire.Conflicts, NonNullable<StartConflicts["conflicts"]>>>,
  Expect<Same<keyof Wire.Draft, keyof SetupDraft>>,
  Expect<Same<Required<Wire.StepDraft>, SetupDraft["steps"][number]>>,
  Expect<Same<Required<Wire.Launch>, SetupDraft["launch"]>>,
];
