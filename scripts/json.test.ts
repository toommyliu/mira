import assert from "node:assert/strict";
import { test } from "node:test";

import { start } from "../packages/mira/src/bootstrap.ts";
import * as Fs from "../packages/mira/src/fs.ts";
import * as Http from "../packages/mira/src/http.ts";
import { connect, deliver } from "../packages/mira/src/native.ts";

const json = '\uFEFF{"name":"a\uFEFFb"}';
const malformed = ["{", "\uFEFF{", "\uFEFF\uFEFF{}", " \uFEFF{}"];

async function run(script: () => Generator) {
  const result = await new Promise<unknown[]>((resolve) => {
    start(script, (...args: unknown[]) => resolve(args));
  });
  assert.deepEqual(result, ["completed"]);
}

test("Fs.readJson ignores one leading BOM and Fs.read preserves the file", async () => {
  let text = json;
  connect({
    beginExit: () => assert.fail(),
    beginLogout: () => assert.fail(),
    call(id) {
      queueMicrotask(() => deliver(id, JSON.stringify({ ok: { ok: true, value: text } })));
    },
    cancel: () => assert.fail(),
    ask: () => assert.fail(),
    dismiss: () => assert.fail(),
    status: () => assert.fail(),
  });

  function* script() {
    const path = "save.json";
    assert.equal(yield* Fs.read(path), json);
    assert.deepEqual(yield* Fs.readJson(path), { name: "a\uFEFFb" });
    for (text of malformed) {
      try {
        yield* Fs.readJson(path);
        assert.fail("Expected invalid JSON");
      } catch (error) {
        assert.ok(error instanceof Fs.FileError);
        assert.equal(error.reason, "invalidJson");
      }
    }
  }

  await run(script);
});

test("Http.json ignores one leading BOM and preserves the response text", async () => {
  const response = { url: "https://example.com", status: 200, ok: true, headers: {}, text: json };

  function* script() {
    assert.deepEqual(yield* Http.json(response), { name: "a\uFEFFb" });
    assert.equal(response.text, json);
    for (const text of malformed) {
      try {
        yield* Http.json({ ...response, text });
        assert.fail("Expected invalid JSON");
      } catch (error) {
        assert.ok(error instanceof Http.ResponseError);
        assert.equal(error.reason, "invalidJson");
        assert.equal(error.response.text, text);
      }
    }
  }

  await run(script);
});
