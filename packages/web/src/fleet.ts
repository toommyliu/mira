import type {
  Account,
  AccountId,
  Action,
  Changes,
  DialogId,
  DialogRequest,
  Fleet,
  JobId,
  Row,
  ScriptId,
  Setup,
  SetupId,
  TabId,
} from "./api.ts";
import type { Order, RunInputs, Target } from "./commands.ts";
import { character, place } from "./facts.ts";
import { reuse } from "./reuse.ts";
import { hasWords } from "./words.ts";

export type MemberKey = { kind: "account"; id: AccountId } | { kind: "tab"; tabId: TabId };

export type Member = {
  key: MemberKey;
  name: string;
  account: Account | null;
  row: Row;
};

export type Scope = { kind: "all" } | { kind: "setup"; id: SetupId };

function patched<T extends Row | Setup>(
  rows: readonly T[],
  changes:
    | readonly (readonly [number, T | string | Row["place"]])[]
    | { from: number; to: number; rows: readonly T[] },
): readonly T[] {
  if ("from" in changes) {
    return rows.slice(0, changes.from).concat(changes.rows, rows.slice(changes.to));
  }
  if (changes.length === 0) return rows;
  const next = [...rows];
  for (const [at, row] of changes) {
    const object = row !== null && typeof row === "object";
    if (object && !("cell" in row)) {
      next[at] = row;
      continue;
    }
    const current = rows[at];
    if (!current || !("script" in current)) throw new Error("Update without a tab or account");
    if (object) {
      next[at] = { ...current, place: row };
      continue;
    }
    if (current.script === null) {
      throw new Error("Activity update without a script");
    }
    next[at] = { ...current, script: { ...current.script, activity: row } };
  }
  return next;
}

export const applyChanges = (fleet: Fleet, changes: Changes): Fleet => ({
  ...changes,
  accounts: patched(fleet.accounts, changes.accounts),
  tabs: patched(fleet.tabs, changes.tabs),
  setups: patched(fleet.setups, changes.setups),
});

const accountMember = reuse((account: Account): Member => ({
  key: { kind: "account", id: account.id },
  name: account.name,
  account,
  row: account,
}));

const tabMember = reuse((row: Row): readonly Member[] =>
  row.tabId === null
    ? []
    : [{ key: { kind: "tab", tabId: row.tabId }, name: row.title ?? "", account: null, row }],
);

export const members = (fleet: Fleet): Member[] => [
  ...fleet.accounts.map(accountMember),
  ...fleet.tabs.flatMap(tabMember),
];

export const sameKey = (a: MemberKey, b: MemberKey) =>
  a.kind === "account"
    ? b.kind === "account" && a.id === b.id
    : b.kind === "tab" && a.tabId === b.tabId;

export const keyText = (key: MemberKey) =>
  key.kind === "account" ? `account:${key.id}` : `tab:${key.tabId}`;

export function find(all: readonly Member[], key: MemberKey): Member | null {
  return all.find((member) => sameKey(member.key, key)) ?? null;
}

export function matches({ name, account, row }: Member, query: string): boolean {
  return hasWords(
    [
      name,
      account?.username ?? null,
      row.statusLabel,
      row.script?.name ?? null,
      place(row),
      character(row),
    ],
    query,
  );
}

export function backLabel(fleet: Fleet, scope: Scope, home: string): string {
  return scope.kind === "setup" ? (setupOf(fleet, scope.id)?.name ?? home) : home;
}

export function setupOf(fleet: Fleet, id: SetupId): Setup | null {
  return fleet.setups.find((setup) => setup.id === id) ?? null;
}

export function inScope(all: readonly Member[], fleet: Fleet, scope: Scope): readonly Member[] {
  if (scope.kind === "all") return all;
  const setup = setupOf(fleet, scope.id);
  if (setup === null) return [];
  const ids = new Set(setup.members);
  return all.filter((member) => member.key.kind === "account" && ids.has(member.key.id));
}

export const blocked = (row: Row) => row.status === "needsYou";

export const can = (row: Row, action: Action) => row.actions.includes(action);

export const serverKey = (name: string) => name.replace(/[A-Z]/g, (letter) => letter.toLowerCase());

export const currentServerKey = ({ row }: Member) => {
  const name = row.place?.server;
  return name == null ? null : serverKey(name);
};

export function target(member: Member, fleet: Fleet): Target | null {
  const { tabId, revision } = member.row;
  if (tabId !== null && revision !== null) return { tabId, revision };
  if (member.account === null) return null;
  return { accountId: member.account.id, accountsRevision: fleet.accountsRevision };
}

export function tabTarget(row: Row): { tabId: TabId; revision: number } | null {
  return row.tabId === null || row.revision === null
    ? null
    : { tabId: row.tabId, revision: row.revision };
}

export type Repair = "launch" | "login" | "restart" | "close";

export type Fix =
  | { kind: "reply"; tabId: TabId; dialogId: DialogId; request: DialogRequest }
  | { kind: "inputs"; tabId: TabId; scriptId: ScriptId; jobId: JobId }
  | { kind: "server" }
  | { kind: "repair"; action: Repair }
  | { kind: "retry"; scriptId: ScriptId }
  | { kind: "none" };

const REPAIRS: Readonly<
  Record<
    "loginFailed" | "disconnected" | "gameFailed" | "openFailed",
    readonly Exclude<Repair, "restart">[]
  >
> = {
  loginFailed: ["login"],
  disconnected: ["login"],
  gameFailed: ["close"],
  openFailed: ["launch", "login"],
};

export function fixOf(row: Row): Fix {
  const blocker = row.blocker;
  const none: Fix = { kind: "none" };
  if (blocker === null) return none;
  const scriptId = row.script?.id ?? null;
  switch (blocker.kind) {
    case "dialog":
      return row.tabId === null || !can(row, "reply_dialog")
        ? none
        : { kind: "reply", tabId: row.tabId, dialogId: blocker.dialogId, request: blocker.request };
    case "missingInput":
      return row.tabId !== null &&
        row.revision !== null &&
        scriptId !== null &&
        blocker.jobId !== undefined &&
        (can(row, "run") || can(row, "replace"))
        ? { kind: "inputs", tabId: row.tabId, scriptId, jobId: blocker.jobId }
        : none;
    case "chooseServer":
      return can(row, "select_server") ? { kind: "server" } : none;
    case "scriptError":
      if (can(row, "restart")) return { kind: "repair", action: "restart" };
      return scriptId !== null && (can(row, "run") || can(row, "replace"))
        ? { kind: "retry", scriptId }
        : none;
    case "loginFailed":
    case "disconnected":
    case "gameFailed":
    case "openFailed": {
      const action = REPAIRS[blocker.kind].find((each) => can(row, each));
      return action === undefined ? none : { kind: "repair", action };
    }
  }
}

export type Simple = Repair | "stop";

export function simpleOrder(member: Member, fleet: Fleet, action: Simple): Order | null {
  switch (action) {
    case "launch":
      return member.account === null
        ? null
        : {
            type: "launch",
            accountId: member.account.id,
            accountsRevision: fleet.accountsRevision,
          };
    case "login":
    case "restart": {
      const tab = tabTarget(member.row);
      return tab === null ? null : { type: action, ...tab };
    }
    case "close":
    case "stop": {
      const to = target(member, fleet);
      return to === null ? null : { type: action, target: to };
    }
  }
}

export function runOrder(
  member: Member,
  fleet: Fleet,
  scriptId: ScriptId,
  inputs: RunInputs,
): Order | null {
  const to = target(member, fleet);
  if (to === null) return null;
  if (can(member.row, "run")) return { type: "run", target: to, scriptId, inputs };
  if (can(member.row, "replace")) return { type: "replace", target: to, scriptId, inputs };
  return null;
}
