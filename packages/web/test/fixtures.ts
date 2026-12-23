import * as Schema from "effect/Schema";

import { type Entry, type Fleet, ScriptId, StreamId, Token, decodeFleet } from "../src/api.ts";

export const token = Schema.decodeSync(Token)("token");
export const live = {
  kind: "live" as const,
  streamId: Schema.decodeSync(StreamId)("stream"),
};

export function row(over: Record<string, unknown> = {}) {
  return {
    presence: "open",
    status: "running",
    statusLabel: "Running",
    login: "online",
    percent: null,
    attempt: null,
    tabId: 1,
    revision: 7,
    title: null,
    setup: null,
    place: { server: "Artix", area: "battleon", cell: "Enter" },
    character: { class: "Rogue", level: 80 },
    script: { id: "hunt", name: "Hunt", phase: "running", activity: "Killing", since: 0 },
    blocker: null,
    queue: { paused: false, waiting: [] },
    actions: ["stop", "close", "replace", "enqueue"],
    ...over,
  };
}

export function account(id: string, over: Record<string, unknown> = {}) {
  return { ...row(over), id, name: id, username: id, preferredServer: null };
}

export function fleet(over: Record<string, unknown> = {}): Fleet {
  const decoded = decodeFleet(
    JSON.stringify({
      api: 4,
      instance: "instance",
      revision: 1,
      accountsRevision: 3,
      display: { tabRows: [], tabHeight: "fit" },
      accounts: [],
      tabs: [],
      setups: [],
      ...over,
    }),
  );
  if (decoded._tag === "Failure") throw new Error(String(decoded.cause));
  return decoded.value;
}

export function entry(id: string, over: Partial<Entry> = {}): Entry {
  return {
    id: Schema.decodeSync(ScriptId)(id),
    source: null,
    folder: null,
    name: id,
    description: null,
    tags: [],
    kind: "typescript",
    presets: [],
    ...over,
  };
}

export function only<T>(list: readonly T[]): T {
  const [first] = list;
  if (first === undefined || list.length !== 1)
    throw new Error(`expected one item, got ${list.length}`);
  return first;
}
