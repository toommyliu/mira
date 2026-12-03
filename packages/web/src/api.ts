import * as Schema from "effect/Schema";

export const Login = Schema.Literals([
  "loading",
  "loggingIn",
  "retrying",
  "chooseServer",
  "online",
  "reconnecting",
  "disconnected",
  "failed",
  "broken",
]);

export const Phase = Schema.Literals([
  "queued",
  "running",
  "needsInput",
  "stopping",
  "finished",
  "stopped",
  "failed",
]);

const Text = Schema.optionalKey(Schema.String);

export const Row = Schema.Struct({
  id: Schema.String,
  setup: Text,
  title: Schema.String,
  login: Login,
  percent: Schema.optionalKey(Schema.Int),
  attempt: Schema.optionalKey(Schema.Tuple([Schema.Int, Schema.Int])),
  server: Text,
  area: Text,
  cell: Text,
  class: Text,
  level: Schema.optionalKey(Schema.Int),
  script: Schema.optionalKey(
    Schema.Struct({
      name: Schema.String,
      phase: Phase,
      since: Schema.optionalKey(Schema.Int),
    }),
  ),
  queue: Schema.optionalKey(
    Schema.Struct({
      waiting: Schema.Int,
      paused: Schema.optionalKey(Schema.Boolean),
    }),
  ),
});
export type Row = typeof Row.Type;

export const Snapshot = Schema.Struct({
  api: Schema.Literal(1),
  revision: Schema.Int,
  tabs: Schema.Array(Row),
});
export type Snapshot = typeof Snapshot.Type;

export const Line = Schema.Struct({
  id: Schema.Int,
  at: Schema.Int,
  level: Schema.Literals(["debug", "info", "warn", "error"]),
  text: Schema.String,
  detail: Text,
  run: Schema.optionalKey(Schema.Boolean),
  repeats: Schema.optionalKey(Schema.Int),
});
export type Line = typeof Line.Type;

export const LogEvent = Schema.Struct({
  reset: Schema.optionalKey(Schema.Int),
  gap: Schema.optionalKey(Schema.Boolean),
  closed: Schema.optionalKey(Schema.Boolean),
  repeat: Schema.optionalKey(Line),
  lines: Schema.optionalKey(Schema.Array(Line)),
});
export type LogEvent = typeof LogEvent.Type;

const Paired = Schema.Struct({ token: Schema.String });

export const decodeSnapshot = Schema.decodeUnknownExit(Schema.fromJsonString(Snapshot));
export const decodeLog = Schema.decodeUnknownExit(Schema.fromJsonString(LogEvent));
const decodePaired = Schema.decodeUnknownExit(Paired);

const TOKEN = "mira.token";

export function savedToken(): string | null {
  try {
    return localStorage.getItem(TOKEN);
  } catch {
    return null;
  }
}

export function forgetToken(): void {
  try {
    localStorage.removeItem(TOKEN);
  } catch {
    return;
  }
}

export type PairResult =
  | { kind: "paired"; token: string }
  | { kind: "expired" }
  | { kind: "refused" }
  | { kind: "failed" };

export async function pair(grant: string): Promise<PairResult> {
  const response = await fetch("/api/v1/pair", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ grant }),
  }).catch(() => null);
  if (response === null) return { kind: "failed" };
  if (response.status === 410) return { kind: "expired" };
  if (response.status === 403) return { kind: "refused" };
  if (!response.ok) return { kind: "failed" };
  const paired = decodePaired(await response.json().catch(() => null));
  if (paired._tag === "Failure") return { kind: "failed" };
  try {
    localStorage.setItem(TOKEN, paired.value.token);
  } catch {
    return { kind: "failed" };
  }
  return { kind: "paired", token: paired.value.token };
}
