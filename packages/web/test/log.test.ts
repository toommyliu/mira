import assert from "node:assert/strict";
import { test } from "node:test";
import * as Schema from "effect/Schema";

import { TabId, decodeLog } from "../src/api.ts";
import { exactClock } from "../src/facts.ts";
import {
  KEEP_LINES,
  type Log,
  applyLog,
  createLogScroll,
  emptyLog,
  logText,
  searchLog,
} from "../src/log.ts";

const tab = Schema.decodeSync(TabId);

function event(value: unknown) {
  const decoded = decodeLog(JSON.stringify(value));
  if (decoded._tag === "Failure") throw new Error(String(decoded.cause));
  return decoded.value;
}

const line = (id: number, text: string, extra: Record<string, unknown> = {}) => ({
  id,
  at: 1_000 * id,
  level: "info",
  text,
  ...extra,
});

const texts = (log: Log) =>
  log.items.map((item) =>
    item.kind === "line"
      ? `${item.line.text}${item.line.repeats === undefined ? "" : ` x${item.line.repeats}`}`
      : "gap",
  );

const apply = (log: Log, ...events: unknown[]) =>
  events.reduce<Log>((current, next) => applyLog(current, event(next)), log);

test("merges lifecycle lines and output into one chronological log", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 1, reset: 0, lines: [line(1, "Started Hunt", { run: true }), line(2, "Killing")] },
    { tabId: 1, lines: [line(3, "Finished Hunt", { run: true })] },
  );
  assert.deepEqual(texts(log), ["Started Hunt", "Killing", "Finished Hunt"]);
});

test("a reset replaces the backlog, even at zero", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 1, lines: [line(1, "old")] },
    { tabId: 1, reset: 0, lines: [line(9, "fresh")] },
  );
  assert.deepEqual(texts(log), ["fresh"]);
});

test("a repeat updates its line in place", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 1, lines: [line(1, "Waiting", { level: "warn" }), line(2, "Kill")] },
    { tabId: 1, repeat: { id: 1, at: 1500, repeats: 3 } },
  );
  assert.deepEqual(log.items, [
    { kind: "line", line: line(1, "Waiting", { level: "warn", at: 1500, repeats: 3 }) },
    { kind: "line", line: line(2, "Kill") },
  ]);
});

test("a gap marks evicted lines once between pages", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 1, lines: [line(1, "a")] },
    { tabId: 1, gap: true, lines: [line(5, "e")] },
  );
  assert.deepEqual(texts(log), ["a", "gap", "e"]);
  assert.deepEqual(texts(apply(emptyLog(tab(1)), { tabId: 1, gap: true, lines: [line(5, "e")] })), [
    "e",
  ]);
});

test("ignores pages for other tabs and marks the tab closed", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 2, lines: [line(1, "elsewhere")] },
    { tabId: 1, lines: [line(1, "here")] },
    { tabId: 1, closed: true },
  );
  assert.deepEqual(texts(log), ["here"]);
  assert.equal(log.closed, true);
});

test("keeps the newest lines", () => {
  const lines = Array.from({ length: KEEP_LINES + 20 }, (_, id) => line(id, `line ${id}`));
  const log = apply(emptyLog(tab(1)), { tabId: 1, lines });
  assert.equal(log.items.length, KEEP_LINES);
  assert.deepEqual(texts(log).at(0), "line 20");
});

test("writes levels, repeats, details and trimmed lines as text", () => {
  const log = apply(
    emptyLog(tab(1)),
    {
      tabId: 1,
      lines: [line(1, "Started Hunt", { run: true }), line(2, "Waiting", { repeats: 3 })],
    },
    {
      tabId: 1,
      gap: true,
      lines: [
        line(7, "Low on potions", { level: "warn" }),
        line(8, "Hunt failed", { level: "error", detail: "No such monster\nat hunt.ts:4" }),
      ],
    },
  );
  assert.equal(
    logText(log.items),
    [
      `${exactClock(1_000)} Started Hunt`,
      `${exactClock(2_000)} Waiting (×3)`,
      "Older lines were trimmed.",
      `${exactClock(7_000)} WARN Low on potions`,
      `${exactClock(8_000)} ERROR Hunt failed`,
      "No such monster",
      "at hunt.ts:4",
    ].join("\n"),
  );
});

test("writes times to the millisecond", () => {
  const written = (at: number) =>
    logText(apply(emptyLog(tab(1)), { tabId: 1, lines: [line(1, "Killed", { at })] }).items);
  assert.notEqual(written(1_005), written(1_006));
});

test("searches messages and details whatever their case, and leaves out gaps", () => {
  const log = apply(
    emptyLog(tab(1)),
    { tabId: 1, lines: [line(1, "Joining Battleon")] },
    {
      tabId: 1,
      gap: true,
      lines: [
        line(5, "Hunt failed", { level: "error", detail: "No path to battleon" }),
        line(6, "Idle"),
      ],
    },
  );
  const found = (query: string) => texts({ ...log, items: searchLog(log.items, query) });
  assert.deepEqual(found(" BATTLEON "), ["Joining Battleon", "Hunt failed"]);
  assert.deepEqual(found("battleon failed"), ["Hunt failed"]);
  assert.deepEqual(found("ultra"), []);
  assert.deepEqual(found("  "), ["Joining Battleon", "gap", "Hunt failed", "Idle"]);
});

test("follows new output until the reader scrolls up, and again on another account", () => {
  const scroll = createLogScroll();
  const open = emptyLog(tab(1));
  const view = { scrollHeight: 1_000, scrollTop: 600, clientHeight: 400 };
  scroll.follow(open, view);
  assert.equal(view.scrollTop, 1_000);

  view.scrollTop = 200;
  scroll.onScroll(tab(1), view);
  view.scrollHeight = 1_200;
  scroll.follow(open, view);
  assert.equal(view.scrollTop, 200);

  scroll.follow({ ...open, tab: null, closed: true }, view);
  assert.equal(view.scrollTop, 200);

  scroll.follow(emptyLog(null), view);
  view.scrollTop = 0;
  scroll.follow(open, view);
  assert.equal(view.scrollTop, 1_200);
});
