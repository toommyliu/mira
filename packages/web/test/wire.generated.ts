export type TabAction = "run" | "replace" | "stop" | "login";
export type Phase =
  | "queued"
  | "running"
  | "needsInput"
  | "stopping"
  | "finished"
  | "stopped"
  | "failed";
export type Level = "debug" | "info" | "warn" | "error";
export type ConflictChoice = "replace" | "enqueue" | "skip";
export type Queue = { readonly waiting: number; readonly paused?: boolean };
export type TabScript = {
  readonly name: string;
  readonly activity?: string;
  readonly phase: Phase;
  readonly since?: number;
};
export type Row = {
  readonly id: string;
  readonly setup?: string;
  readonly title: string;
  readonly login: string;
  readonly percent?: number;
  readonly attempt?: readonly [number, number];
  readonly server?: string;
  readonly area?: string;
  readonly cell?: string;
  readonly class?: string;
  readonly level?: number;
  readonly script?: TabScript;
  readonly queue?: Queue;
  readonly revision: number;
  readonly actions?: ReadonlyArray<TabAction>;
};
export type Setup = {
  readonly id: string;
  readonly name: string;
  readonly script?: string;
  readonly members: number;
  readonly running: number;
  readonly waiting?: number;
  readonly done: number;
};
export type Snapshot = {
  readonly api: number;
  readonly revision: number;
  readonly tabs: ReadonlyArray<Row>;
  readonly setups?: ReadonlyArray<Setup>;
};
export type Line = {
  readonly id: number;
  readonly at: number;
  readonly level: Level;
  readonly text: string;
  readonly detail?: string;
  readonly run?: boolean;
  readonly repeats?: number;
};
export type LogEvent = {
  readonly reset?: number;
  readonly gap?: boolean;
  readonly repeat?: Line;
  readonly lines?: ReadonlyArray<Line>;
};
export type Script = {
  readonly id: string;
  readonly name: string;
  readonly folder?: string;
  readonly source?: string;
};
export type Catalog = { readonly scripts: ReadonlyArray<Script> };
export type Pairing = { readonly grant: string };
export type Paired = { readonly token: string };
export type Expected = { readonly revision: number; readonly script?: string | null };
export type SetupOrder = {
  readonly id: string;
  readonly name: string;
  readonly conflicts?: ConflictChoice | null;
  readonly confirm?: string | null;
};
export type Problem = { readonly error: string };
export type Conflicting = {
  readonly error: string;
  readonly names: ReadonlyArray<string>;
  readonly confirm: string;
};
