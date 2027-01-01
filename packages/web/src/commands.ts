import {
  post,
  postBulk,
  type AccountId,
  type DialogId,
  type Instance,
  type JobId,
  type Posted,
  type PresetId,
  type RunEffect,
  type ScriptId,
  type SetupId,
  type TabId,
  type Token,
  type Trigger,
} from "./api.ts";
import type { Link } from "./stream.ts";

export type TabTarget = { tabId: TabId; revision: number };
export type AccountTarget = { accountId: AccountId; accountsRevision: number };
export type Target = TabTarget | AccountTarget;

export type InputValue = string | number | boolean | null | readonly string[];
export type Values = Readonly<Record<string, InputValue>>;

export type RunInputs =
  | { kind: "current" }
  | { kind: "preset"; id: PresetId }
  | { kind: "overrides"; values: Values };

export type Answer =
  | { kind: "accept"; text?: string }
  | { kind: "cancel" }
  | { kind: "pick"; index: number };

export type SetupDraft = {
  name: string;
  steps: readonly { scriptId: ScriptId; presetId: PresetId | null }[];
  members: readonly AccountId[];
  launch: { grid: boolean; newWindow: boolean };
};

export type StartConflicts =
  | { conflicts?: "enqueue" | "skip" }
  | { conflicts: "replace"; confirm: string };

export type Same = "leave" | "restart";

export type Order =
  | {
      type: "plan_run";
      accounts: readonly AccountId[];
      scriptId: ScriptId;
      values: Readonly<Record<string, unknown>>;
      same: Same;
    }
  | {
      type: "run_account";
      target: AccountTarget & {
        tabId: TabId | null;
        revision: number | null;
        launchJob: JobId | null;
        inputsRevision: number;
        same: Same;
        effect: RunEffect;
      };
      scriptId: ScriptId;
      inputs: RunInputs;
    }
  | ({ type: "launch" } & AccountTarget)
  | { type: "close" | "stop"; target: Target }
  | ({ type: "login" | "restart" } & TabTarget)
  | { type: "run" | "replace" | "enqueue"; target: Target; scriptId: ScriptId; inputs: RunInputs }
  | ({ type: "answer_inputs"; jobId: JobId; scriptId: ScriptId; values: Values } & TabTarget)
  | { type: "reply_dialog"; tabId: TabId; dialogId: DialogId; reply: Answer }
  | { type: "check_servers" }
  | ({ type: "select_server"; server: string } & TabTarget)
  | ({ type: "pause_queue" | "resume_queue" | "skip_current" | "clear_queue" } & TabTarget)
  | ({ type: "move_queued"; jobId: JobId; toIndex: number } & TabTarget)
  | ({ type: "remove_queued"; jobId: JobId } & TabTarget)
  | ({ type: "start_setup"; setupId: SetupId; name: string } & StartConflicts)
  | { type: "stop_setup"; setupId: SetupId; name: string }
  | { type: "create_setup"; accountsRevision: number; setup: SetupDraft }
  | { type: "update_setup"; setupId: SetupId; accountsRevision: number; setup: SetupDraft }
  | {
      type: "duplicate_setup" | "delete_setup" | "clear_schedule";
      setupId: SetupId;
      accountsRevision: number;
    }
  | { type: "set_schedule"; setupId: SetupId; accountsRevision: number; trigger: Trigger };

export type Sent = Posted | { kind: "offline"; reason: string };

export type Captured = { readonly instance: Instance; readonly orders: readonly Order[] };

const RECONNECTS = "Available once Mira reconnects";
const LOST: Sent = {
  kind: "offline",
  reason: "Lost the connection to Mira. Check the latest status before trying again.",
};

type Live = Extract<Link, { kind: "live" }>;

export const blocked = (link: Link) => (link.kind === "live" ? null : unavailable(link));

function unavailable(link: Exclude<Link, Live>): string {
  switch (link.kind) {
    case "connecting":
    case "retrying":
    case "paused":
      return RECONNECTS;
    case "outdated":
      return "Reload the page to use the updated Mira";
    case "signedOut":
      return "Pair this browser again";
  }
}

type Context = { token: Token; link: Link; instance: Instance | null };

async function unlessLost<T>(answer: Promise<T>, { lost }: Live): Promise<T | null> {
  const answered = new AbortController();
  const gone = new Promise<null>((resolve) => {
    lost.addEventListener("abort", () => resolve(null), { signal: answered.signal });
  });
  try {
    return await Promise.race([answer, gone]);
  } finally {
    answered.abort();
  }
}

export async function send({ token, link, instance }: Context, order: Order): Promise<Sent> {
  if (link.kind !== "live") return { kind: "offline", reason: unavailable(link) };
  if (instance === null) return { kind: "offline", reason: RECONNECTS };
  const command = { instance, sentAt: link.time(), ...order };
  return (await unlessLost(post(token, "/api/v1/commands", command), link)) ?? LOST;
}

export async function sendAll<Job extends { order: Order }>(
  { token, link, instance }: Context,
  jobs: readonly Job[],
): Promise<readonly (Job & { sent: Sent })[]> {
  const all = (sent: Sent) => jobs.map((job) => ({ ...job, sent }));
  if (jobs.length === 0) return [];
  if (link.kind !== "live") return all({ kind: "offline", reason: unavailable(link) });
  if (instance === null) return all({ kind: "offline", reason: RECONNECTS });
  const bulk = { instance, sentAt: link.time(), commands: jobs.map(({ order }) => order) };
  const answers = await unlessLost(postBulk(token, bulk), link);
  if (answers === null) return all(LOST);
  return jobs.map((job, index) => ({ ...job, sent: answers[index] ?? { kind: "unreachable" } }));
}
