import {
  post,
  type AccountId,
  type DialogId,
  type Instance,
  type JobId,
  type Posted,
  type PresetId,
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

export type Order =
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

export function blocked(link: Link): string | null {
  switch (link.kind) {
    case "live":
      return null;
    case "connecting":
    case "retrying":
    case "paused":
      return "Available once Mira reconnects";
    case "outdated":
      return "Reload the page to use the updated Mira";
    case "signedOut":
      return "Pair this browser again";
  }
}

export async function send(
  context: { token: Token; link: Link; instance: Instance | null },
  order: Order,
): Promise<Sent> {
  const reason = blocked(context.link);
  if (reason !== null || context.instance === null) {
    return { kind: "offline", reason: reason ?? "Available once Mira reconnects" };
  }
  return post(context.token, "/api/v1/commands", { instance: context.instance, ...order });
}
