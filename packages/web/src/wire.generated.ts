export const API = 16;
export type Values = Readonly<Record<string, unknown>>;
export type AccountId = string;
export type SetupId = string;
export type QueuedJobId = number;
export type DialogId = number;
export type Request =
  | ({ readonly op: "alert" } & { readonly message: string; readonly title: string | null })
  | ({ readonly op: "confirm" } & {
      readonly message: string;
      readonly title: string | null;
      readonly confirm: string | null;
      readonly cancel: string | null;
    })
  | ({ readonly op: "prompt" } & {
      readonly message: string;
      readonly title: string | null;
      readonly default: string | null;
      readonly placeholder: string | null;
    })
  | ({ readonly op: "choose" } & {
      readonly message: string;
      readonly title: string | null;
      readonly choices: ReadonlyArray<string>;
    });
export type Days = ReadonlyArray<"Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun">;
export type ScheduleTrigger = {
  readonly at: string;
  readonly days: Days;
  readonly restartInterrupted?: true;
};
export type RunEffect = "starts" | "opens" | "logsIn" | "stops" | "clears" | "stays";
export type Same = "leave" | "restart";
export type RunTarget = {
  readonly accountId: AccountId;
  readonly accountsRevision: number;
  readonly inputsRevision: number;
  readonly tabId?: number | null;
  readonly revision?: number | null;
  readonly launchJob?: QueuedJobId | null;
  readonly same: Same;
  readonly effect: RunEffect;
};
export type Standing = "needsYou" | "starting" | "running" | "done" | "idle" | "offline";
export type Place = {
  readonly server: string | null;
  readonly area: string | null;
  readonly cell: string | null;
};
export type Character = { readonly level: number | null; readonly class: string | null };
export type PresenceName = "open" | "waitingToLogIn" | "waitingToOpen" | "unopened" | "closed";
export type LoginState =
  | "offline"
  | "loading"
  | "loggingIn"
  | "chooseServer"
  | "online"
  | "reconnecting"
  | "disconnected"
  | "loggedOut"
  | "failed"
  | "broken";
export type Phase =
  | "loaded"
  | "queued"
  | "held"
  | "running"
  | "needsInput"
  | "stopping"
  | "finished"
  | "stopped"
  | "failed";
export type TabAction =
  | "launch"
  | "close"
  | "login"
  | "stop"
  | "restart"
  | "run"
  | "replace"
  | "enqueue"
  | "reply_dialog"
  | "select_server"
  | "pause_queue"
  | "resume_queue"
  | "skip_current"
  | "move_queued"
  | "remove_queued"
  | "clear_queue";
export type Blocker =
  | ({ readonly kind: "dialog" } & {
      readonly label: string;
      readonly dialogId: DialogId;
      readonly request: Request;
    })
  | ({ readonly kind: "missingInput" } & { readonly label: string; readonly jobId?: QueuedJobId })
  | ({
      readonly kind:
        | "chooseServer"
        | "loginFailed"
        | "disconnected"
        | "gameFailed"
        | "scriptError"
        | "openFailed";
    } & { readonly label: string });
export type Next =
  | ({ readonly kind: "at" } & { readonly at: string })
  | { readonly kind: "paused" | "overdue" };
export type Time = { readonly kind: "running" | "ended" } & { readonly at: number };
export type QueuedJob = {
  readonly id: QueuedJobId;
  readonly index: number;
  readonly scriptId: string | null;
  readonly name: string;
};
export type Queue = { readonly paused: boolean; readonly waiting: ReadonlyArray<QueuedJob> };
export type TabScript = {
  readonly id: string | null;
  readonly name: string | null;
  readonly path: string;
  readonly phase: Phase;
  readonly activity: string | null;
  readonly time: Time | null;
};
export type LastRun = { readonly at: string; readonly label: string; readonly started: boolean };
export type Plan = {
  readonly trigger: ScheduleTrigger;
  readonly last: LastRun | null;
  readonly next: Next | null;
};
export type Row = {
  readonly presence: PresenceName;
  readonly status: Standing;
  readonly statusLabel: string;
  readonly login: LoginState;
  readonly percent: number | null;
  readonly attempt: readonly [number, number] | null;
  readonly tabId: number | null;
  readonly revision: number | null;
  readonly title: string | null;
  readonly setup: string | null;
  readonly place: Place | null;
  readonly character: Character | null;
  readonly script: TabScript | null;
  readonly blocker: Blocker | null;
  readonly queue: Queue;
  readonly actions: ReadonlyArray<TabAction>;
};
export type AccountRow = {
  readonly id: AccountId;
  readonly name: string;
  readonly username: string;
  readonly preferredServer: string | null;
  readonly runEffect: RunEffect;
  readonly launchJob: QueuedJobId | null;
} & Row;
export type SetupStep = {
  readonly scriptId: string | null;
  readonly name: string;
  readonly presetId: string | null;
  readonly presetName: string | null;
};
export type LaunchOptions = { readonly grid: boolean; readonly newWindow: boolean };
export type SetupRow = {
  readonly id: SetupId;
  readonly name: string;
  readonly steps: ReadonlyArray<SetupStep>;
  readonly summary: string | null;
  readonly members: ReadonlyArray<AccountId>;
  readonly launch: LaunchOptions;
  readonly running: number;
  readonly waiting: number;
  readonly needsYou: number;
  readonly stoppable: boolean;
  readonly planned: Plan | null;
};
export type FleetClock = {
  readonly zone: string | null;
  readonly refresh: string;
  readonly defaultStart: string;
};
export type Head = {
  readonly api: number;
  readonly instance: string;
  readonly revision: number;
  readonly accountsRevision: number;
  readonly scriptsRevision: number;
  readonly recentScript: string | null;
  readonly clock: FleetClock;
};
export type Fleet = {
  readonly accounts: ReadonlyArray<AccountRow>;
  readonly tabs: ReadonlyArray<Row>;
  readonly setups: ReadonlyArray<SetupRow>;
} & Head;
export type ServerState = "idle" | "running" | "done" | "failed";
export type Server = {
  readonly name: string;
  readonly players: number;
  readonly capacity: number;
  readonly online: boolean;
  readonly members: boolean;
  readonly pingMs: number | null;
};
export type Servers = {
  readonly servers: ReadonlyArray<Server>;
  readonly status: ServerState;
  readonly ageMs: number | null;
  readonly ready: boolean;
  readonly stale: boolean;
};
export type Level = "debug" | "info" | "warn" | "error";
export type LineJson = {
  readonly id: number;
  readonly at: number;
  readonly level: Level;
  readonly text: string;
  readonly detail?: string;
  readonly run?: true;
  readonly repeats?: number;
};
export type Repeat = { readonly id: number; readonly at: number; readonly repeats: number };
export type Hello = {
  readonly api: number;
  readonly instance: string;
  readonly streamId: string;
  readonly time: number;
};
export type LogEvent = {
  readonly tabId: number;
  readonly reset?: number;
  readonly gap?: true;
  readonly repeat?: Repeat;
  readonly lines?: ReadonlyArray<LineJson>;
};
export type Closed = { readonly tabId: number; readonly closed: boolean };
export type Paired = { readonly token: string };
export type Problem = { readonly error: string };
export type Conflicting = {
  readonly error: string;
  readonly names: ReadonlyArray<string>;
  readonly confirm: string;
};
export type ScheduleConflict = { readonly error: string; readonly overlap: boolean };
export type Answered = { readonly status: number; readonly body: unknown };
export type Created = { readonly effects?: ReadonlyArray<RunEffect>; readonly setupId?: SetupId };
export type PresetSummary = { readonly id: string; readonly name: string };
export type SourceType = "folder" | "package" | "skua";
export type ScriptKind = "typescript" | "skua";
export type InputKind =
  | ({ readonly kind: "text" } & { readonly required: boolean; readonly default: string })
  | ({ readonly kind: "multiText" } & {
      readonly required: boolean;
      readonly default: ReadonlyArray<string>;
    })
  | ({ readonly kind: "number" } & {
      readonly integer: boolean;
      readonly min: number | null;
      readonly max: number | null;
      readonly default: number | null;
    })
  | ({ readonly kind: "boolean" } & { readonly default: boolean })
  | ({ readonly kind: "select" } & {
      readonly options: ReadonlyArray<string>;
      readonly default: string | null;
    })
  | ({ readonly kind: "multiSelect" } & {
      readonly options: ReadonlyArray<string>;
      readonly default: ReadonlyArray<string>;
    });
export type InputField = {
  readonly key: string;
  readonly group: string | null;
  readonly label: string;
  readonly description: string | null;
} & InputKind;
export type Preset = { readonly id: string; readonly name: string; readonly values: Values };
export type Source = { readonly id: number; readonly name: string; readonly kind: SourceType };
export type Entry = {
  readonly id: string;
  readonly name: string;
  readonly source: number | null;
  readonly folder: string | null;
  readonly description: string | null;
  readonly tags: ReadonlyArray<string>;
  readonly kind: ScriptKind;
  readonly presets: ReadonlyArray<PresetSummary>;
  readonly presetsRevision: number;
};
export type Library = {
  readonly sources: ReadonlyArray<Source>;
  readonly entries: ReadonlyArray<Entry>;
};
export type ScriptPresets = {
  readonly id: string;
  readonly presets: ReadonlyArray<PresetSummary>;
  readonly presetsRevision: number;
};
export type RunPreset = { readonly replaced?: ReadonlyArray<string> } & Preset;
export type ScriptInputs = {
  readonly fields: ReadonlyArray<InputField>;
  readonly unread: boolean;
  readonly presets: ReadonlyArray<RunPreset>;
  readonly current: Values;
  readonly replaced?: ReadonlyArray<string>;
  readonly defaults: Values;
};
export type Pairing = { readonly grant: string };
export type Follow = { readonly streamId: string; readonly tabId: number | null };
export type Launch = { readonly newWindow?: boolean; readonly grid?: boolean };
export type Conflicts = "replace" | "enqueue" | "skip";
export type Target =
  | { readonly tabId: number; readonly revision: number }
  | { readonly accountId: string; readonly accountsRevision: number };
export type Inputs =
  | { readonly kind: "current" }
  | ({ readonly kind: "preset" } & { readonly id: string })
  | ({ readonly kind: "overrides" } & { readonly values: Values });
export type Answer =
  | ({ readonly kind: "accept" } & { readonly text?: string | null })
  | { readonly kind: "cancel" }
  | ({ readonly kind: "pick" } & { readonly index: number });
export type Script = {
  readonly target: Target;
  readonly scriptId: string;
  readonly inputs?: Inputs;
};
export type StepDraft = { readonly scriptId: string; readonly presetId?: string | null };
export type Draft = {
  readonly name: string;
  readonly steps: ReadonlyArray<StepDraft>;
  readonly members: ReadonlyArray<string>;
  readonly launch?: Launch;
};
export type Action =
  | ({ readonly type: "launch" } & {
      readonly accountId: string;
      readonly accountsRevision: number;
    })
  | ({ readonly type: "close" | "stop" } & { readonly target: Target })
  | ({
      readonly type:
        | "login"
        | "restart"
        | "pause_queue"
        | "resume_queue"
        | "skip_current"
        | "clear_queue";
    } & { readonly tabId: number; readonly revision: number })
  | ({ readonly type: "plan_run" } & {
      readonly accounts: ReadonlyArray<AccountId>;
      readonly scriptId: string;
      readonly values: Values;
      readonly same: Same;
    })
  | ({ readonly type: "run_account" } & {
      readonly target: RunTarget;
      readonly scriptId: string;
      readonly inputs: Inputs;
    })
  | ({ readonly type: "run" | "replace" | "enqueue" } & Script)
  | ({ readonly type: "answer_inputs" } & {
      readonly tabId: number;
      readonly revision: number;
      readonly jobId: QueuedJobId;
      readonly scriptId: string;
      readonly values: Values;
    })
  | ({ readonly type: "reply_dialog" } & {
      readonly tabId: number;
      readonly dialogId: DialogId;
      readonly reply: Answer;
    })
  | ({ readonly type: "select_server" } & {
      readonly tabId: number;
      readonly revision: number;
      readonly server: string;
    })
  | ({ readonly type: "move_queued" } & {
      readonly tabId: number;
      readonly revision: number;
      readonly jobId: QueuedJobId;
      readonly toIndex: number;
    })
  | ({ readonly type: "remove_queued" } & {
      readonly tabId: number;
      readonly revision: number;
      readonly jobId: QueuedJobId;
    })
  | ({ readonly type: "start_setup" } & {
      readonly setupId: SetupId;
      readonly name: string;
      readonly conflicts?: Conflicts | null;
      readonly confirm?: string | null;
    })
  | ({ readonly type: "stop_setup" } & { readonly setupId: SetupId; readonly name: string })
  | ({ readonly type: "create_setup" } & {
      readonly accountsRevision: number;
      readonly setup: Draft;
    })
  | ({ readonly type: "update_setup" } & {
      readonly accountsRevision: number;
      readonly setupId: SetupId;
      readonly setup: Draft;
    })
  | ({ readonly type: "duplicate_setup" | "delete_setup" | "clear_schedule" } & {
      readonly accountsRevision: number;
      readonly setupId: SetupId;
    })
  | ({ readonly type: "set_schedule" } & {
      readonly accountsRevision: number;
      readonly setupId: SetupId;
      readonly trigger: ScheduleTrigger;
    });
export type Command = { readonly instance: string; readonly sentAt: number } & Action;
export type Bulk = {
  readonly instance: string;
  readonly sentAt: number;
  readonly commands: ReadonlyArray<Action>;
};
