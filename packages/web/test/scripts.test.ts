import assert from "node:assert/strict";
import { test } from "node:test";

import { createScriptList } from "../src/scripts.ts";
import { entry, token } from "./fixtures.ts";

const { signal } = new AbortController();
const listing = (...ids: string[]) => ({ sources: [], entries: ids.map((id) => entry(id)) });

function serving(t: test.TestContext) {
  const asked: { etag: string | null; answer: (response: Response) => void }[] = [];
  t.mock.method(
    globalThis,
    "fetch",
    (_: string, init: RequestInit) =>
      new Promise((answer) => {
        asked.push({ etag: new Headers(init.headers).get("If-None-Match"), answer });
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
  assert.equal(asked[1]?.etag, '"one"');
  asked[1]?.answer(new Response(null, { status: 304 }));
  const again = await second;
  assert.ok(again.kind === "ok" && again.value === held);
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
