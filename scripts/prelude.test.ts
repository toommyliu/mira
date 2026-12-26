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

test("UTF-8 round-trips ASCII, BMP and astral characters", (t) => {
  installPrelude(t);
  const text = "Aé水😀\u{10ffff}";
  const bytes = new TextEncoder().encode(text);
  assert.equal(new TextDecoder().decode(bytes), text);
});

test("TextEncoder replaces lone high and low surrogates", (t) => {
  installPrelude(t);
  assert.deepEqual(
    new TextEncoder().encode("\ud800A\udfff"),
    Uint8Array.of(0xef, 0xbf, 0xbd, 0x41, 0xef, 0xbf, 0xbd),
  );
});

test("TextDecoder rejects invalid leads, overlong encodings, surrogates and out-of-range code points", (t) => {
  installPrelude(t);
  const decoder = new TextDecoder();
  assert.equal(decoder.decode(Uint8Array.of(0x80, 0xbf)), "\ufffd\ufffd");
  for (const bytes of [
    [0xc0, 0x80],
    [0xe0, 0x9f, 0xbf],
    [0xf0, 0x8f, 0xbf, 0xbf],
    [0xed, 0xa0, 0x80],
    [0xed, 0xbf, 0xbf],
    [0xf4, 0x90, 0x80, 0x80],
    [0xf5, 0x80, 0x80, 0x80],
    [0xff],
  ]) {
    assert.equal(decoder.decode(new Uint8Array(bytes)), "\ufffd".repeat(bytes.length));
  }
});

test("TextDecoder replaces each incomplete sequence once and preserves the next character", (t) => {
  installPrelude(t);
  const decoder = new TextDecoder();
  for (const prefix of [[0xc2], [0xe2, 0x82], [0xf0, 0x9f, 0x98]]) {
    assert.equal(decoder.decode(Uint8Array.of(...prefix)), "\ufffd");
    assert.equal(decoder.decode(Uint8Array.of(...prefix, 0x41)), "\ufffdA");
    assert.equal(decoder.decode(Uint8Array.of(...prefix, 0xc3, 0xa9)), "\ufffdé");
  }
  assert.equal(decoder.decode(Uint8Array.of(0x41, 0xe2, 0x82, 0xac).subarray(1, 3)), "\ufffd");
});

test("TextDecoder matches Node at every split across a BOM, valid and malformed UTF-8", (t) => {
  const NodeTextDecoder = TextDecoder;
  const valid = new TextEncoder().encode("\ufeffAé€😀\ufeff");
  const invalid = [0xe0, 0x9f, 0xed, 0xa0, 0xf0, 0x8f, 0xf4, 0x90];
  const bytes = Uint8Array.of(...valid, ...invalid, 0xe2, 0x82, 0x41, 0xf0, 0x9f);
  installPrelude(t);
  for (const ignoreBOM of [false, true]) {
    const expected = new NodeTextDecoder("utf-8", { ignoreBOM });
    const decoder = new TextDecoder("utf-8", { ignoreBOM });
    assert.equal(decoder.ignoreBOM, expected.ignoreBOM);
    for (let split = 0; split <= bytes.length; split++) {
      for (const chunk of [bytes.subarray(0, split), bytes.subarray(split)]) {
        assert.equal(
          decoder.decode(chunk, { stream: true }),
          expected.decode(chunk, { stream: true }),
        );
      }
      assert.equal(decoder.decode(), expected.decode());
    }
  }
});

test("TextDecoder retains partial characters across empty chunks and reused buffers", (t) => {
  installPrelude(t);
  const decoder = new TextDecoder();
  const bytes = Uint8Array.of(0x41, 0xe2, 0x82, 0xac);
  assert.equal(decoder.decode(new DataView(bytes.buffer, 1, 1), { stream: true }), "");
  bytes[1] = 0;
  assert.equal(decoder.decode(undefined, { stream: true }), "");
  assert.equal(decoder.decode(bytes.subarray(2, 3), { stream: true }), "");
  assert.equal(decoder.decode(bytes.subarray(3)), "€");
  assert.equal(decoder.decode(), "");
});

test("TextDecoder in fatal mode resets after invalid input or an incomplete flush", (t) => {
  installPrelude(t);
  const decoder = new TextDecoder("UTF8", { fatal: true });
  assert.equal(decoder.encoding, "utf-8");
  assert.equal(decoder.fatal, true);
  assert.equal(decoder.decode(Uint8Array.of(0x41, 0xe2), { stream: true }), "A");
  assert.throws(() => decoder.decode(Uint8Array.of(0x41), { stream: true }), TypeError);
  assert.equal(decoder.decode(Uint8Array.of(0xef, 0xbb, 0xbf, 0xc2), { stream: true }), "");
  assert.throws(() => decoder.decode(), TypeError);
  assert.equal(decoder.decode(Uint8Array.of(0x41).buffer), "A");
  assert.throws(() => decoder.decode(Uint8Array.of(0xff)), TypeError);
});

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
