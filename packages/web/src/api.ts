import * as Schema from "effect/Schema";
import { API } from "./wire.generated.ts";
import type * as Wire from "./wire.generated.ts";

export { API };

const Text = Schema.NullOr(Schema.String);
const Millis = Schema.Finite;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export const AccountId = Schema.String.pipe(Schema.brand("AccountId"));
export type AccountId = typeof AccountId.Type;
export const TabId = Schema.Int.pipe(Schema.brand("TabId"));
export type TabId = typeof TabId.Type;
export const SetupId = Schema.String.pipe(
  Schema.check(Schema.isPattern(UUID)),
  Schema.brand("SetupId"),
);
export type SetupId = typeof SetupId.Type;
export const ScriptId = Schema.String.pipe(Schema.brand("ScriptId"));
export type ScriptId = typeof ScriptId.Type;
export const PresetId = Schema.String.pipe(Schema.brand("PresetId"));
export type PresetId = typeof PresetId.Type;
const JobId = Schema.Int.pipe(Schema.brand("JobId"));
export type JobId = typeof JobId.Type;
const DialogId = Schema.Int.pipe(Schema.brand("DialogId"));
export type DialogId = typeof DialogId.Type;
export const StreamId = Schema.String.pipe(Schema.brand("StreamId"));
export type StreamId = typeof StreamId.Type;
const Instance = Schema.String.pipe(Schema.brand("Instance"));
export type Instance = typeof Instance.Type;

export const Status = Schema.Literals([
  "needsYou",
  "starting",
  "running",
  "done",
  "idle",
  "offline",
]);
export type Status = typeof Status.Type;

export const Presence = Schema.Literals([
  "open",
  "waitingToLogIn",
  "waitingToOpen",
  "unopened",
  "closed",
]);

export const Login = Schema.Literals([
  "offline",
  "loading",
  "loggingIn",
  "chooseServer",
  "online",
  "reconnecting",
  "disconnected",
  "loggedOut",
  "failed",
  "broken",
]);

export const Phase = Schema.Literals([
  "loaded",
  "queued",
  "held",
  "running",
  "needsInput",
  "stopping",
  "finished",
  "stopped",
  "failed",
]);
export type Phase = typeof Phase.Type;

export const Action = Schema.Literals([
  "launch",
  "close",
  "login",
  "stop",
  "restart",
  "run",
  "replace",
  "enqueue",
  "reply_dialog",
  "select_server",
  "pause_queue",
  "resume_queue",
  "skip_current",
  "move_queued",
  "remove_queued",
  "clear_queue",
]);
export type Action = typeof Action.Type;

const DialogRequest = Schema.Union([
  Schema.Struct({ op: Schema.Literal("alert"), message: Schema.String, title: Text }),
  Schema.Struct({
    op: Schema.Literal("confirm"),
    message: Schema.String,
    title: Text,
    confirm: Text,
    cancel: Text,
  }),
  Schema.Struct({
    op: Schema.Literal("prompt"),
    message: Schema.String,
    title: Text,
    default: Text,
    placeholder: Text,
  }),
  Schema.Struct({
    op: Schema.Literal("choose"),
    message: Schema.String,
    title: Text,
    choices: Schema.Array(Schema.String),
  }),
]);
export type DialogRequest = typeof DialogRequest.Type;

const Blocker = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("dialog"),
    label: Schema.String,
    dialogId: DialogId,
    request: DialogRequest,
  }),
  Schema.Struct({
    kind: Schema.Literal("missingInput"),
    label: Schema.String,
    jobId: Schema.optionalKey(JobId),
  }),
  Schema.Struct({
    kind: Schema.Literals([
      "chooseServer",
      "loginFailed",
      "disconnected",
      "gameFailed",
      "scriptError",
      "openFailed",
    ]),
    label: Schema.String,
  }),
]);
export type Blocker = typeof Blocker.Type;

const QueuedJob = Schema.Struct({
  id: JobId,
  index: Schema.Int,
  scriptId: Schema.NullOr(ScriptId),
  name: Schema.String,
});
export type QueuedJob = typeof QueuedJob.Type;

const Place = Schema.Struct({ server: Text, area: Text, cell: Text });
const rowFields = {
  presence: Presence,
  status: Status,
  statusLabel: Schema.String,
  login: Login,
  percent: Schema.NullOr(Schema.Finite),
  attempt: Schema.NullOr(Schema.Tuple([Schema.Int, Schema.Int])),
  tabId: Schema.NullOr(TabId),
  revision: Schema.NullOr(Schema.Int),
  title: Text,
  setup: Text,
  place: Schema.NullOr(Place),
  character: Schema.NullOr(Schema.Struct({ class: Text, level: Schema.NullOr(Schema.Int) })),
  script: Schema.NullOr(
    Schema.Struct({
      id: Schema.NullOr(ScriptId),
      name: Text,
      path: Schema.String,
      phase: Phase,
      activity: Text,
      time: Schema.NullOr(
        Schema.Struct({ kind: Schema.Literals(["running", "ended"]), at: Millis }),
      ),
    }),
  ),
  blocker: Schema.NullOr(Blocker),
  queue: Schema.Struct({ paused: Schema.Boolean, waiting: Schema.Array(QueuedJob) }),
  actions: Schema.Array(Action),
};

const Row = Schema.Struct(rowFields);
export type Row = typeof Row.Type;

const RunEffect = Schema.Literals(["starts", "opens", "logsIn", "stops", "clears", "stays"]);
export type RunEffect = typeof RunEffect.Type;

const Account = Schema.Struct({
  runEffect: RunEffect,
  launchJob: Schema.NullOr(JobId),
  ...rowFields,
  id: AccountId,
  name: Schema.String,
  username: Schema.String,
  preferredServer: Text,
});
export type Account = typeof Account.Type;

const SetupStep = Schema.Struct({
  scriptId: Schema.NullOr(ScriptId),
  name: Schema.String,
  presetId: Schema.NullOr(PresetId),
  presetName: Text,
});
export type SetupStep = typeof SetupStep.Type;

export const Day = Schema.Literals(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
export type Day = typeof Day.Type;

const Trigger = Schema.Struct({
  at: Schema.String,
  days: Schema.Array(Day),
  restartInterrupted: Schema.optionalKey(Schema.Literal(true)),
});
export type Trigger = typeof Trigger.Type;

const Planned = Schema.Struct({
  trigger: Trigger,
  last: Schema.NullOr(
    Schema.Struct({ at: Schema.String, label: Schema.String, started: Schema.Boolean }),
  ),
  next: Schema.NullOr(
    Schema.Union([
      Schema.Struct({ kind: Schema.Literal("at"), at: Schema.String }),
      Schema.Struct({ kind: Schema.Literals(["paused", "overdue"]) }),
    ]),
  ),
});
export type Planned = typeof Planned.Type;

const Setup = Schema.Struct({
  id: SetupId,
  name: Schema.String,
  steps: Schema.Array(SetupStep),
  summary: Text,
  members: Schema.Array(AccountId),
  launch: Schema.Struct({ grid: Schema.Boolean, newWindow: Schema.Boolean }),
  running: Schema.Int,
  waiting: Schema.Int,
  needsYou: Schema.Int,
  stoppable: Schema.Boolean,
  planned: Schema.NullOr(Planned),
});
export type Setup = typeof Setup.Type;

const head = {
  api: Schema.Literal(API),
  instance: Instance,
  revision: Schema.Int,
  accountsRevision: Schema.Int,
  scriptsRevision: Schema.Int,
  recentScript: Schema.NullOr(ScriptId),
  clock: Schema.Struct({ zone: Text, refresh: Schema.String, defaultStart: Schema.String }),
};

export const Fleet = Schema.Struct({
  ...head,
  accounts: Schema.Array(Account),
  tabs: Schema.Array(Row),
  setups: Schema.Array(Setup),
});
export type Fleet = typeof Fleet.Type;

const changedRows = <S extends Schema.Top, Change extends Schema.Top>(row: S, change: Change) =>
  Schema.Union([
    Schema.Array(Schema.Tuple([Schema.Int, change])),
    Schema.Struct({ from: Schema.Int, to: Schema.Int, rows: Schema.Array(row) }),
  ]);

export const Changes = Schema.Struct({
  ...head,
  accounts: changedRows(Account, Schema.Union([Text, Account, Place])),
  tabs: changedRows(Row, Schema.Union([Text, Row, Place])),
  setups: changedRows(Setup, Setup),
});
export type Changes = typeof Changes.Type;

export const MiraTime = Schema.Int.pipe(Schema.brand("MiraTime"));
export type MiraTime = typeof MiraTime.Type;

export const Hello = Schema.Struct({
  api: Schema.Finite,
  instance: Instance,
  streamId: StreamId,
  time: MiraTime,
});
export type Hello = typeof Hello.Type;

const Level = Schema.Literals(["debug", "info", "warn", "error"]);
const LogLine = Schema.Struct({
  id: Schema.Int,
  at: Millis,
  level: Level,
  text: Schema.String,
  detail: Schema.optionalKey(Schema.String),
  run: Schema.optionalKey(Schema.Literal(true)),
  repeats: Schema.optionalKey(Schema.Int),
});
export type LogLine = typeof LogLine.Type;

export const LogEvent = Schema.Union([
  Schema.Struct({ tabId: TabId, closed: Schema.Literal(true) }),
  Schema.Struct({
    tabId: TabId,
    reset: Schema.optionalKey(Schema.Int),
    gap: Schema.optionalKey(Schema.Literal(true)),
    repeat: Schema.optionalKey(Schema.Struct({ id: Schema.Int, at: Millis, repeats: Schema.Int })),
    lines: Schema.optionalKey(Schema.Array(LogLine)),
  }),
]);
export type LogEvent = typeof LogEvent.Type;

const Preset = Schema.Struct({ id: PresetId, name: Schema.String });
export type Preset = typeof Preset.Type;

export const Library = Schema.Struct({
  sources: Schema.Array(
    Schema.Struct({
      id: Schema.Int,
      name: Schema.String,
      kind: Schema.Literals(["folder", "package", "skua"]),
    }),
  ),
  entries: Schema.Array(
    Schema.Struct({
      id: ScriptId,
      source: Schema.NullOr(Schema.Int),
      folder: Text,
      name: Schema.String,
      description: Text,
      tags: Schema.Array(Schema.String),
      kind: Schema.Literals(["typescript", "skua"]),
      presets: Schema.Array(Preset),
      presetsRevision: Schema.optionalKey(Schema.Int),
    }),
  ),
});
export type Library = typeof Library.Type;
export type Entry = Library["entries"][number];
export type Source = Library["sources"][number];

export const ScriptPresets = Schema.Struct({
  id: ScriptId,
  presets: Schema.Array(Preset),
  presetsRevision: Schema.Int,
});

const fieldBase = {
  key: Schema.String,
  label: Schema.String,
  group: Text,
  description: Text,
};

const InputField = Schema.Union([
  Schema.Struct({
    ...fieldBase,
    kind: Schema.Literal("text"),
    required: Schema.Boolean,
    default: Schema.String,
  }),
  Schema.Struct({
    ...fieldBase,
    kind: Schema.Literal("multiText"),
    required: Schema.Boolean,
    default: Schema.Array(Schema.String),
  }),
  Schema.Struct({
    ...fieldBase,
    kind: Schema.Literal("number"),
    integer: Schema.Boolean,
    min: Schema.NullOr(Schema.Finite),
    max: Schema.NullOr(Schema.Finite),
    default: Schema.NullOr(Schema.Finite),
  }),
  Schema.Struct({ ...fieldBase, kind: Schema.Literal("boolean"), default: Schema.Boolean }),
  Schema.Struct({
    ...fieldBase,
    kind: Schema.Literal("select"),
    options: Schema.Array(Schema.String),
    default: Text,
  }),
  Schema.Struct({
    ...fieldBase,
    kind: Schema.Literal("multiSelect"),
    options: Schema.Array(Schema.String),
    default: Schema.Array(Schema.String),
  }),
]);
export type InputField = typeof InputField.Type;

const Values = Schema.Record(Schema.String, Schema.Unknown);
const Replaced = Schema.optionalKey(Schema.Array(Schema.String));

export const ScriptInputs = Schema.Struct({
  fields: Schema.Array(InputField),
  unread: Schema.Boolean,
  presets: Schema.Array(Schema.Struct({ ...Preset.fields, values: Values, replaced: Replaced })),
  current: Values,
  replaced: Replaced,
  defaults: Values,
});
export type ScriptInputs = typeof ScriptInputs.Type;

export const Servers = Schema.Struct({
  status: Schema.Literals(["idle", "running", "done", "failed"]),
  ageMs: Schema.NullOr(Millis),
  ready: Schema.Boolean,
  stale: Schema.Boolean,
  servers: Schema.Array(
    Schema.Struct({
      name: Schema.String,
      players: Schema.Int,
      capacity: Schema.Int,
      online: Schema.Boolean,
      members: Schema.Boolean,
      pingMs: Schema.NullOr(Millis),
    }),
  ),
});
export type Servers = typeof Servers.Type;
export type Server = Servers["servers"][number];

export const Problem = Schema.Struct({
  overlap: Schema.optionalKey(Schema.Boolean),
  error: Schema.String,
  names: Schema.optionalKey(Schema.Array(Schema.String)),
  confirm: Schema.optionalKey(Schema.String),
});
export const Created = Schema.Struct({
  setupId: Schema.optionalKey(SetupId),
  effects: Schema.optionalKey(Schema.Array(RunEffect)),
});
export const Answered = Schema.Struct({ status: Schema.Int, body: Schema.Unknown });

export const decodeFleet = Schema.decodeUnknownExit(Schema.fromJsonString(Fleet));
export const decodeChanges = Schema.decodeUnknownExit(Schema.fromJsonString(Changes));
export const decodeHello = Schema.decodeUnknownExit(Schema.fromJsonString(Hello));
export const decodeBeat = Schema.decodeUnknownExit(Schema.fromJsonString(MiraTime));
export const decodeLog = Schema.decodeUnknownExit(Schema.fromJsonString(LogEvent));
const decodeLibrary = Schema.decodeUnknownExit(
  Schema.Union([Library, Schema.Array(ScriptPresets)]),
);
const decodeInputs = Schema.decodeUnknownExit(ScriptInputs);
const decodeServers = Schema.decodeUnknownExit(Servers);
const decodeProblem = Schema.decodeUnknownExit(Problem);
const decodeCreated = Schema.decodeUnknownExit(Created);
const decodeAnswers = Schema.decodeUnknownExit(Schema.Array(Answered));

export const Token = Schema.String.pipe(Schema.brand("Token"));
export type Token = typeof Token.Type;
export const Paired = Schema.Struct({ token: Token });
export type Session = typeof Paired.Type;
const decodePaired = Schema.decodeUnknownExit(Paired);
const decodeSession = Schema.decodeUnknownExit(Schema.fromJsonString(Paired));

export const SESSION = "mira.session";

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
    body: JSON.stringify({ grant } satisfies Wire.Pairing),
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

export type Fetched<T> =
  | { kind: "ok"; value: T }
  | { kind: "refused"; error: string }
  | { kind: "signedOut" }
  | { kind: "unreachable" };

export const UNREACHABLE = "Couldn't reach Mira. Check that it's open on your Mac, then try again.";
const UNREADABLE = "Mira sent something this page can't read. Reload the page.";
const REFUSED = "Mira refused the request. Reload the page and try again.";

type Refusal = {
  error: string;
  overlap?: boolean;
  names: readonly string[];
  confirm: string | null;
};

async function bodyOf(response: Response): Promise<{ body: unknown } | null> {
  try {
    return { body: await response.json() };
  } catch (error) {
    return error instanceof SyntaxError ? { body: null } : null;
  }
}

function refusal(body: unknown): Refusal {
  const decoded = decodeProblem(body);
  if (decoded._tag === "Failure") return { error: REFUSED, names: [], confirm: null };
  return { names: [], confirm: null, ...decoded.value };
}

type Decode<T> = (input: unknown) => { _tag: "Success"; value: T } | { _tag: "Failure" };

const get = (token: Token, path: string, signal?: AbortSignal, headers?: Record<string, string>) =>
  fetch(path, {
    headers: { Authorization: `Bearer ${token}`, ...headers },
    cache: "no-store",
    signal: signal ?? null,
  }).catch(() => null);

async function received<T>(response: Response | null, decode: Decode<T>): Promise<Fetched<T>> {
  if (response === null) return { kind: "unreachable" };
  if (response.status === 401) return { kind: "signedOut" };
  const answer = await bodyOf(response);
  if (answer === null) return { kind: "unreachable" };
  if (!response.ok) return { kind: "refused", error: refusal(answer.body).error };
  const decoded = decode(answer.body);
  return decoded._tag === "Success"
    ? { kind: "ok", value: decoded.value }
    : { kind: "refused", error: UNREADABLE };
}

const read = async <T>(token: Token, path: string, decode: Decode<T>, signal?: AbortSignal) =>
  received(await get(token, path, signal), decode);

export type Listing = { library: Library; etag: string | null; catalog: string | null };

export async function scripts(
  token: Token,
  held: Listing | null,
  signal?: AbortSignal,
): Promise<Fetched<Listing>> {
  const response = await get(token, "/api/v1/scripts", signal, {
    ...(held?.etag ? { "If-None-Match": held.etag } : {}),
    ...(held?.catalog ? { "Mira-Catalog": held.catalog } : {}),
  });
  if (held !== null && response?.status === 304) return { kind: "ok", value: held };
  const answer = await received(response, decodeLibrary);
  if (answer.kind !== "ok") return answer;
  const catalog = response?.headers.get("Mira-Catalog") ?? null;
  const etag = response?.headers.get("ETag") ?? null;
  if ("sources" in answer.value)
    return { kind: "ok", value: { library: answer.value, etag, catalog } };
  if (catalog === null || held?.catalog !== catalog) return { kind: "refused", error: UNREADABLE };
  const byId = new Map(answer.value.map((row) => [row.id, row]));
  const entries = held.library.entries.map((entry) => {
    const update = byId.get(entry.id);
    if (update) return { ...entry, ...update };
    if (entry.presets.length === 0 && !entry.presetsRevision) return entry;
    return { ...entry, presets: [], presetsRevision: 0 };
  });
  return { kind: "ok", value: { library: { ...held.library, entries }, catalog, etag } };
}

export const inputs = (token: Token, id: ScriptId, signal: AbortSignal) =>
  read(token, `/api/v1/scripts/${encodeURIComponent(id)}/inputs`, decodeInputs, signal);
export const servers = (token: Token) => read(token, "/api/v1/servers", decodeServers);

export type Posted =
  | { kind: "ok"; setupId: SetupId | null; effects?: readonly RunEffect[] }
  | ({ kind: "refused"; status: number } & Refusal)
  | { kind: "signedOut" }
  | { kind: "unreachable" };

type Requests = {
  "/api/v1/commands": Wire.Command;
  "/api/v1/events/follow": Wire.Follow;
};

async function request(
  token: Token,
  path: string,
  sending: unknown,
  signal?: AbortSignal,
): Promise<{ status: number; body: unknown } | null> {
  const response = await fetch(path, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(sending),
    signal: signal ?? null,
  }).catch(() => null);
  const answer = response === null ? null : await bodyOf(response);
  return response === null || answer === null ? null : { status: response.status, ...answer };
}

function posted(status: number, body: unknown): Posted {
  if (status === 401) return { kind: "signedOut" };
  if (status < 200 || status > 299) return { kind: "refused", status, ...refusal(body) };
  const created = decodeCreated(body);
  return {
    kind: "ok",
    ...(created._tag === "Success" ? created.value : {}),
    setupId: created._tag === "Success" ? (created.value.setupId ?? null) : null,
  };
}

export async function post<Path extends keyof Requests>(
  token: Token,
  path: Path,
  body: Requests[Path],
  signal?: AbortSignal,
): Promise<Posted> {
  const answer = await request(token, path, body, signal);
  return answer === null ? { kind: "unreachable" } : posted(answer.status, answer.body);
}

export async function postBulk(token: Token, bulk: Wire.Bulk): Promise<readonly Posted[]> {
  const all = (each: Posted) => bulk.commands.map(() => each);
  const answer = await request(token, "/api/v1/commands/bulk", bulk);
  if (answer === null) return all({ kind: "unreachable" });
  if (answer.status !== 200) return all(posted(answer.status, answer.body));
  const answers = decodeAnswers(answer.body);
  return answers._tag === "Success"
    ? answers.value.map((answer) => posted(answer.status, answer.body))
    : all({ kind: "unreachable" });
}

export const isAccountId = Schema.is(AccountId);
export const isTabId = Schema.is(TabId);
export const isSetupId = Schema.is(SetupId);
