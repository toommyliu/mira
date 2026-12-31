import assert from "node:assert/strict";
import { test } from "node:test";

import { createScriptList } from "../src/scripts.ts";
import { entry, token } from "./fixtures.ts";

const { signal } = new AbortController();
const listing = (...ids: string[]) => ({ sources: [], entries: ids.map((id) => entry(id)) });

function serving(t: test.TestContext) {
  const asked: { headers: Headers; answer: (response: Response) => void }[] = [];
  t.mock.method(
    globalThis,
    "fetch",
    (_: string, init: RequestInit) =>
      new Promise((answer) => {
        asked.push({ headers: new Headers(init.headers), answer });
      }),
  );
  const answer = (at: number, body: unknown, etag: string) =>
    asked[at]?.answer(Response.json(body, { headers: { ETag: etag } }));
  return { asked, answer };
}

test("a dialog that opens during a preload shares its request", async (t) => {
  const { asked, answer } = serving(t);
  const list = createScriptList(token);
  list.preload("a:1", signal);
  const opened = list.ask("a:1", signal);
  answer(0, listing("hunt"), '"one"');
  assert.deepEqual(await opened, { kind: "ok", value: listing("hunt") });
  list.preload("a:1", signal);
  assert.equal(asked.length, 1);
});

test("an unchanged list keeps the scripts the page already holds", async (t) => {
  const { asked, answer } = serving(t);
  const list = createScriptList(token);
  const first = list.ask("a:1", signal);
  answer(0, listing("hunt"), '"one"');
  await first;
  const held = list.held("a:1");
  const second = list.ask("a:1", signal);
  assert.equal(asked[1]?.headers.get("If-None-Match"), '"one"');
  asked[1]?.answer(new Response(null, { status: 304 }));
  const again = await second;
  assert.ok(again.kind === "ok" && again.value === held);
});

test("a preset refresh replaces all preset state for the same catalog", async (t) => {
  const { asked } = serving(t);
  const list = createScriptList(token);
  const load = (body: unknown) => {
    const next = list.ask(`a:${asked.length}`, signal);
    asked.at(-1)?.answer(Response.json(body, { headers: { "Mira-Catalog": "a:1" } }));
    return next;
  };
  const previous = { presets: [{ id: "daily", name: "Daily" }], presetsRevision: 1 };
  const renamed = { id: "farm", presets: [{ id: "daily", name: "Gold" }], presetsRevision: 4 };
  await load({
    sources: [],
    entries: [
      { ...entry("hunt"), ...previous },
      { ...entry("farm"), ...previous },
    ],
  });
  await load([renamed]);
  assert.equal(asked[1]?.headers.get("Mira-Catalog"), "a:1");
  assert.deepEqual(list.held("a:1"), {
    sources: [],
    entries: [entry("hunt", { presetsRevision: 0 }), { ...entry("farm"), ...renamed }],
  });
});

test("a failed request keeps the held scripts and asks again next time", async (t) => {
  const { asked, answer } = serving(t);
  const list = createScriptList(token);
  const first = list.ask("a:1", signal);
  answer(0, listing("hunt"), '"one"');
  await first;
  const second = list.ask("a:2", signal);
  asked[1]?.answer(new Response("{}", { status: 503 }));
  assert.equal((await second).kind, "refused");
  assert.deepEqual(list.held("a:1"), listing("hunt"));
  assert.equal(list.held("a:2"), null);
  list.preload("a:2", signal);
  assert.equal(asked.length, 3);
});

test("a late answer doesn't replace a newer list", async (t) => {
  const { answer } = serving(t);
  const list = createScriptList(token);
  const older = list.ask("a:1", signal);
  const newer = list.ask("a:2", signal);
  answer(1, listing("hunt", "farm"), '"two"');
  await newer;
  answer(0, listing("hunt"), '"one"');
  await older;
  assert.deepEqual(list.held("a:2"), listing("hunt", "farm"));
});
