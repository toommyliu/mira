import * as Schema from "effect/Schema";

import {
  API,
  type Entry,
  type Fleet,
  MiraTime,
  ScriptId,
  StreamId,
  Token,
  decodeFleet,
} from "../src/api.ts";

export const token = Schema.decodeSync(Token)("token");
export const live = {
  kind: "live" as const,
  instance: fleet().instance,
  streamId: Schema.decodeSync(StreamId)("stream"),
  time: () => MiraTime.make(40),
  lost: new AbortController().signal,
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
    script: {
      id: "hunt",
      name: "Hunt",
      path: "scripts/hunt.ts",
      phase: "running",
      activity: "Killing",
      time: { kind: "running", at: 0 },
    },
    blocker: null,
    queue: { paused: false, waiting: [] },
    actions: ["stop", "close", "replace", "enqueue"],
    ...over,
  };
}

export function account(id: string, over: Record<string, unknown> = {}) {
  const state = row(over);
  const runEffect =
    state.tabId === null ? "opens" : state.actions.includes("run") ? "starts" : "stops";
  return {
    runEffect,
    launchJob: null,
    ...state,
    id,
    name: id,
    username: id,
    preferredServer: null,
  };
}

export const FARM = "6f9619ff-8b86-4d01-b42d-00cf4fc964ff";
export const DAILY = "0b0f6a52-3a0f-4c55-9d4e-5a1c2f7e9b11";

export function step(scriptId: string | null, name: string, over: Record<string, unknown> = {}) {
  return { scriptId, name, presetId: null, presetName: null, ...over };
}

export function setup(over: Record<string, unknown> = {}) {
  return {
    id: DAILY,
    name: "Daily",
    steps: [step("hunt", "Hunt Ultra")],
    summary: "Hunt Ultra",
    members: [],
    launch: { grid: false, newWindow: false },
    running: 0,
    waiting: 0,
    needsYou: 0,
    stoppable: false,
    planned: null,
    ...over,
  };
}

export function fleet(over: Record<string, unknown> = {}): Fleet {
  const decoded = decodeFleet(
    JSON.stringify({
      api: API,
      instance: "instance",
      revision: 1,
      accountsRevision: 3,
      scriptsRevision: 1,
      recentScript: "farm",
      clock: { zone: "America/Los_Angeles", refresh: "21:00", defaultStart: "21:05:00" },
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
