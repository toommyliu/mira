import * as Schema from "effect/Schema";

export const API = 4;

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
  "notOpen",
  "starting",
  "running",
  "idle",
  "needsYou",
  "failed",
  "done",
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
  "retrying",
  "chooseServer",
  "online",
  "reconnecting",
  "disconnected",
  "failed",
  "broken",
]);

export const Phase = Schema.Literals([
  "loaded",
  "queued",
  "held",
  "asking",
  "starting",
  "running",
  "needsInput",
  "stopping",
  "finished",
  "exited",
  "stopped",
  "failed",
  "killed",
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

export const TabFact = Schema.Literals(["status", "script", "time", "server", "queue", "activity"]);
export type TabFact = typeof TabFact.Type;
export const TabLine = Schema.Literals(["name", "second", "third", "hidden"]);
export type TabLine = typeof TabLine.Type;

const Display = Schema.Struct({
  tabRows: Schema.Array(Schema.Tuple([TabFact, TabLine])),
  tabHeight: Schema.Literals(["fit", "same"]),
});
export type Display = typeof Display.Type;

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
    kind: Schema.Literals([
      "missingInput",
      "prompt",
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
  place: Schema.NullOr(Schema.Struct({ server: Text, area: Text, cell: Text })),
  character: Schema.NullOr(Schema.Struct({ class: Text, level: Schema.NullOr(Schema.Int) })),
  script: Schema.NullOr(
    Schema.Struct({
      id: Schema.NullOr(ScriptId),
      name: Text,
      path: Schema.String,
      phase: Phase,
      activity: Text,
      since: Schema.NullOr(Millis),
    }),
  ),
  blocker: Schema.NullOr(Blocker),
  queue: Schema.Struct({ paused: Schema.Boolean, waiting: Schema.Array(QueuedJob) }),
  actions: Schema.Array(Action),
};

const Row = Schema.Struct(rowFields);
export type Row = typeof Row.Type;

const Account = Schema.Struct({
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

const Trigger = Schema.Struct({ at: Schema.String, days: Schema.Array(Day) });
export type Trigger = typeof Trigger.Type;

export const RunResult = Schema.Literals([
  "started",
  "noSetup",
  "accountsUnreadable",
  "noScript",
  "noMembers",
  "scriptBroken",
  "dotnetUnavailable",
  "needsInputs",
  "inputsUnreadable",
  "unavailable",
]);
export type RunResult = typeof RunResult.Type;

const Planned = Schema.Struct({
  trigger: Trigger,
  last: Schema.NullOr(Schema.Struct({ at: Schema.String, result: RunResult })),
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
  done: Schema.Int,
  needsYou: Schema.Int,
  failed: Schema.Int,
  stoppable: Schema.Boolean,
  planned: Schema.NullOr(Planned),
});
export type Setup = typeof Setup.Type;

const Dailies = Schema.Struct({
  refresh: Schema.String,
  start: Schema.String,
  moves: Schema.NullOr(Schema.Struct({ on: Schema.String, to: Schema.String })),
});
export type Dailies = typeof Dailies.Type;

export const Fleet = Schema.Struct({
  api: Schema.Literal(API),
  instance: Instance,
  revision: Schema.Int,
  accountsRevision: Schema.Int,
  display: Display,
  clock: Schema.Struct({ zone: Text, dailies: Dailies }),
  accounts: Schema.Array(Account),
  tabs: Schema.Array(Row),
  setups: Schema.Array(Setup),
});
export type Fleet = typeof Fleet.Type;

const Hello = Schema.Struct({ api: Schema.Finite, instance: Instance, streamId: StreamId });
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
    repeat: Schema.optionalKey(LogLine),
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
    }),
  ),
  recents: Schema.Array(ScriptId),
});
export type Library = typeof Library.Type;
export type Entry = Library["entries"][number];
export type Source = Library["sources"][number];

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

export const ScriptInputs = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("typescript"),
    fields: Schema.Array(InputField),
    presets: Schema.Array(Preset),
    current: Values,
    defaults: Values,
  }),
  Schema.Struct({ kind: Schema.Literal("skua"), presets: Schema.Array(Preset) }),
]);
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

const Problem = Schema.Struct({
  error: Schema.String,
  names: Schema.optionalKey(Schema.Array(Schema.String)),
  confirm: Schema.optionalKey(Schema.String),
});
const Created = Schema.Struct({ setupId: Schema.optionalKey(SetupId) });

export const decodeFleet = Schema.decodeUnknownExit(Schema.fromJsonString(Fleet));
export const decodeHello = Schema.decodeUnknownExit(Schema.fromJsonString(Hello));
export const decodeLog = Schema.decodeUnknownExit(Schema.fromJsonString(LogEvent));
const decodeLibrary = Schema.decodeUnknownExit(Library);
const decodeInputs = Schema.decodeUnknownExit(ScriptInputs);
const decodeServers = Schema.decodeUnknownExit(Servers);
const decodeProblem = Schema.decodeUnknownExit(Problem);
const decodeCreated = Schema.decodeUnknownExit(Created);

export const Token = Schema.String.pipe(Schema.brand("Token"));
export type Token = typeof Token.Type;
const Paired = Schema.Struct({ token: Token });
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

export type Fetched<T> =
  | { kind: "ok"; value: T }
  | { kind: "refused"; error: string }
  | { kind: "signedOut" }
  | { kind: "unreachable" };

export const UNREACHABLE = "Couldn't reach Mira. Check that it's open on your Mac, then try again.";
const UNREADABLE = "Mira sent something this page can't read. Reload the page.";
const REFUSED = "Mira refused the request. Reload the page and try again.";

type Refusal = { error: string; names: readonly string[]; confirm: string | null };

async function problem(response: Response): Promise<Refusal> {
  const decoded = decodeProblem(await response.json().catch(() => null));
  if (decoded._tag === "Failure") return { error: REFUSED, names: [], confirm: null };
  const { error, names = [], confirm = null } = decoded.value;
  return { error, names, confirm };
}

async function read<T>(
  token: Token,
  path: string,
  decode: (input: unknown) => { _tag: "Success"; value: T } | { _tag: "Failure" },
): Promise<Fetched<T>> {
  const response = await fetch(path, {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
  }).catch(() => null);
  if (response === null) return { kind: "unreachable" };
  if (response.status === 401) return { kind: "signedOut" };
  if (!response.ok) return { kind: "refused", error: (await problem(response)).error };
  const decoded = decode(await response.json().catch(() => null));
  return decoded._tag === "Success"
    ? { kind: "ok", value: decoded.value }
    : { kind: "refused", error: UNREADABLE };
}

export const library = (token: Token) => read(token, "/api/v1/scripts", decodeLibrary);
export const inputs = (token: Token, id: ScriptId) =>
  read(token, `/api/v1/scripts/${encodeURIComponent(id)}/inputs`, decodeInputs);
export const servers = (token: Token) => read(token, "/api/v1/servers", decodeServers);

export type Posted =
  | { kind: "ok"; setupId: SetupId | null }
  | ({ kind: "refused"; status: number } & Refusal)
  | { kind: "signedOut" }
  | { kind: "unreachable" };

export async function post(
  token: Token,
  path: string,
  body: unknown,
  signal?: AbortSignal,
): Promise<Posted> {
  const response = await fetch(path, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal: signal ?? null,
  }).catch(() => null);
  if (response === null) return { kind: "unreachable" };
  if (response.status === 401) return { kind: "signedOut" };
  if (response.status === 204) return { kind: "ok", setupId: null };
  if (!response.ok)
    return { kind: "refused", status: response.status, ...(await problem(response)) };
  const created = decodeCreated(await response.json().catch(() => null));
  return {
    kind: "ok",
    setupId: created._tag === "Success" ? (created.value.setupId ?? null) : null,
  };
}

export const isAccountId = Schema.is(AccountId);
export const isTabId = Schema.is(TabId);
export const isSetupId = Schema.is(SetupId);
