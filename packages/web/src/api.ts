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

export const Action = Schema.Literals(["run", "replace", "stop", "login"]);
export type Action = typeof Action.Type;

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
      activity: Text,
      since: Schema.optionalKey(Schema.Int),
    }),
  ),
  queue: Schema.optionalKey(
    Schema.Struct({
      waiting: Schema.Int,
      paused: Schema.optionalKey(Schema.Boolean),
    }),
  ),
  revision: Schema.Int,
  actions: Schema.optionalKey(Schema.Array(Action)),
});
export type Row = typeof Row.Type;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export const Setup = Schema.Struct({
  id: Schema.String.pipe(Schema.check(Schema.isPattern(UUID)), Schema.brand("SetupId")),
  name: Schema.String,
  script: Text,
  members: Schema.Int,
  running: Schema.Int,
  waiting: Schema.optionalKey(Schema.Int),
  done: Schema.Int,
});
export type Setup = typeof Setup.Type;

export const Snapshot = Schema.Struct({
  api: Schema.Literal(4),
  revision: Schema.Int,
  tabs: Schema.Array(Row),
  setups: Schema.optionalKey(Schema.Array(Setup)),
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

export const Script = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  folder: Text,
  source: Text,
});
export type Script = typeof Script.Type;

const Catalog = Schema.Struct({ scripts: Schema.Array(Script) });
const Paired = Schema.Struct({ token: Schema.String });
const ScriptProblem = Schema.Literals(["script", "broken", "inputs", "dotnet"]);
const Problem = Schema.Struct({ error: ScriptProblem });

export const decodeSnapshot = Schema.decodeUnknownExit(Schema.fromJsonString(Snapshot));
export const decodeLog = Schema.decodeUnknownExit(Schema.fromJsonString(LogEvent));
const decodePaired = Schema.decodeUnknownExit(Paired);
const decodeCatalog = Schema.decodeUnknownExit(Catalog);
const decodeProblem = Schema.decodeUnknownExit(Problem);
const SetupProblem = Schema.Union([
  Schema.Struct({
    error: Schema.Literal("conflicts"),
    names: Schema.Array(Schema.String),
    confirm: Schema.NonEmptyString,
  }),
  Schema.Struct({
    error: Schema.Union([
      ScriptProblem,
      Schema.Literals(["members", "players", "window", "accounts"]),
    ]),
  }),
]);
const decodeSetupProblem = Schema.decodeUnknownExit(SetupProblem);
const decodeSession = Schema.decodeUnknownExit(Schema.fromJsonString(Paired));

const SESSION = "mira.session";

export type Session = typeof Paired.Type;

export function savedSession(): Session | null {
  try {
    const saved = decodeSession(localStorage.getItem(SESSION));
    return saved._tag === "Success" ? saved.value : null;
  } catch {
    return null;
  }
}

export type PairResult =
  | { kind: "paired"; session: Session }
  | { kind: "expired" }
  | { kind: "refused" }
  | { kind: "failed" };

export async function pair(grant: string): Promise<PairResult> {
  const previous = savedSession();
  const response = await fetch("/api/v1/pair", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(previous === null ? {} : { Authorization: `Bearer ${previous.token}` }),
    },
    body: JSON.stringify({ grant }),
  }).catch(() => null);
  if (response === null) return { kind: "failed" };
  if (response.status === 410) return { kind: "expired" };
  if (response.status === 403) return { kind: "refused" };
  if (!response.ok) return { kind: "failed" };
  const paired = decodePaired(await response.json().catch(() => null));
  if (paired._tag === "Failure") return { kind: "failed" };
  try {
    localStorage.setItem(SESSION, JSON.stringify(paired.value));
  } catch {
    return { kind: "failed" };
  }
  return { kind: "paired", session: paired.value };
}

export type Sent =
  | "sent"
  | "signedOut"
  | "gone"
  | "notNow"
  | "stale"
  | typeof ScriptProblem.Type
  | "failed";

export async function command(
  token: string,
  tab: string,
  action: Action,
  revision: number,
  script?: string,
): Promise<Sent> {
  const response = await fetch(`/api/v1/tabs/${encodeURIComponent(tab)}/${action}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(script === undefined ? { revision } : { revision, script }),
  }).catch(() => null);
  switch (response?.status) {
    case 202:
      return "sent";
    case 401:
      return "signedOut";
    case 404:
      return "gone";
    case 409:
      return "notNow";
    case 412:
      return "stale";
    case 422: {
      const problem = decodeProblem(await response?.json().catch(() => null));
      return problem._tag === "Success" ? problem.value.error : "failed";
    }
    default:
      return "failed";
  }
}

export type Listed =
  | { kind: "listed"; scripts: readonly Script[] }
  | { kind: "signedOut" }
  | { kind: "failed" };

export async function scripts(token: string): Promise<Listed> {
  const response = await fetch("/api/v1/scripts", {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
  }).catch(() => null);
  if (response?.status === 401) return { kind: "signedOut" };
  if (response === null || !response.ok) return { kind: "failed" };
  const catalog = decodeCatalog(await response.json().catch(() => null));
  return catalog._tag === "Success"
    ? { kind: "listed", scripts: catalog.value.scripts }
    : { kind: "failed" };
}

export type SetupOrder =
  | { action: "start"; conflicts?: "enqueue" | "skip" }
  | { action: "start"; conflicts: "replace"; confirm: string }
  | { action: "stop" };

export type SetupSent =
  | { kind: "sent" | "signedOut" | "gone" | "failed" }
  | { kind: Exclude<(typeof SetupProblem.Type)["error"], "conflicts"> }
  | { kind: "conflicts"; names: readonly string[]; confirm: string };

export async function setupCommand(
  token: string,
  { id, name }: Pick<Setup, "id" | "name">,
  order: SetupOrder,
): Promise<SetupSent> {
  const { action, ...rest } = order;
  const response = await fetch(`/api/v1/setups/${action}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify({ id, name, ...rest }),
  }).catch(() => null);
  switch (response?.status) {
    case 202:
      return { kind: "sent" };
    case 401:
      return { kind: "signedOut" };
    case 404:
      return { kind: "gone" };
    case 409:
    case 422:
    case 500: {
      const problem = decodeSetupProblem(await response?.json().catch(() => null));
      if (problem._tag === "Failure") return { kind: "failed" };
      const value = problem.value;
      return value.error === "conflicts"
        ? { kind: "conflicts", names: value.names, confirm: value.confirm }
        : { kind: value.error };
    }
    default:
      return { kind: "failed" };
  }
}
