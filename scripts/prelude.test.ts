import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";

import { AbortController as MiraAbortController } from "../packages/mira/src/abort.ts";
import { install } from "../packages/mira/src/prelude.ts";

test("abort listeners registered with null options run on abort", (t) => {
  const controller = new MiraAbortController();
  const listener = t.mock.fn();
  controller.signal.addEventListener("abort", listener, null);
  controller.abort();
  assert.equal(listener.mock.callCount(), 1);
});

function installPrelude(t: TestContext, now: () => number = () => 0) {
  const globals = {
    AbortController,
    AbortSignal,
    setTimeout,
    setInterval,
    clearTimeout,
    clearInterval,
    console,
    performance,
    TextEncoder,
    TextDecoder,
  };
  t.after(() => {
    Object.assign(globalThis, globals);
  });
  return install({
    inputs: "{}",
    encodeUtf8: () => assert.fail(),
    utf8Decoder: () => () => assert.fail(),
    now,
    log: () => assert.fail(),
    beginExit: () => assert.fail(),
    beginLogout: () => assert.fail(),
    status: () => assert.fail(),
    call: () => assert.fail(),
    cancel: () => assert.fail(),
    ask: () => assert.fail(),
    dismiss: () => assert.fail(),
  });
}

test("TextDecoder rejects unsupported labels, non-buffer input and primitive options", (t) => {
  installPrelude(t);
  const decoder = new TextDecoder();
  assert.throws(() => new TextDecoder("utf-16"), RangeError);
  assert.throws(() => Reflect.construct(TextDecoder, ["utf-8", true]), TypeError);
  assert.throws(() => Reflect.apply(decoder.decode, decoder, [[0x41]]), TypeError);
  assert.throws(() => Reflect.apply(decoder.decode, decoder, [undefined, true]), TypeError);
});

test("elapsed timers run by deadline, keeping registration order for ties", (t) => {
  let now = 0;
  const { runTimers, nextTimer } = installPrelude(t, () => now);
  const fired: string[] = [];
  setTimeout(() => fired.push("late"), 20);
  assert.equal(nextTimer(), 20);
  const cancelled = setTimeout(() => fired.push("cancelled"), 10);
  setTimeout(() => {
    fired.push("first");
    clearTimeout(cancelled);
    setTimeout(() => fired.push("nested"), 0);
  }, 5);
  setTimeout(() => fired.push("second"), 5);
  assert.equal(nextTimer(), 5);

  now = 25;
  runTimers();
  assert.deepEqual(fired, ["first", "second", "late"]);
  assert.equal(nextTimer(), 0);
  runTimers();
  assert.deepEqual(fired, ["first", "second", "late", "nested"]);
  assert.equal(nextTimer(), -1);
});

test("idle ticks skip the clock when empty and respect the next live deadline", (t) => {
  let reads = 0;
  let now = 0;
  const { runTimers, nextTimer } = installPrelude(t, () => {
    reads++;
    return now;
  });
  runTimers();
  assert.equal(reads, 0);

  const early = setTimeout(() => assert.fail(), 5);
  let ticks = 0;
  const interval = setInterval(() => ticks++, 10);
  assert.equal(nextTimer(), 5);
  clearTimeout(early);
  const later = setTimeout(() => assert.fail(), 20);
  assert.equal(nextTimer(), 10);
  clearTimeout(later);
  now = 5;
  runTimers();
  assert.equal(ticks, 0);
  now = 10;
  runTimers();
  assert.equal(ticks, 1);
  assert.equal(nextTimer(), 10);
  clearInterval(interval);
  assert.equal(nextTimer(), -1);
});
