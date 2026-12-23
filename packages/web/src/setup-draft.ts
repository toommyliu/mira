import type { AccountId, Assignment, Entry, Fleet, PresetId, ScriptId, SetupId } from "./api.ts";
import type { SetupDraft } from "./commands.ts";
import { setupOf } from "./fleet.ts";
import type { Option } from "./select.tsx";

export type Pick =
  | { kind: "none" }
  | { kind: "script"; scriptId: ScriptId; presetId: PresetId | null; name: string }
  | { kind: "missing"; name: string };

export type Row = { accountId: AccountId; name: string; on: boolean; script: Pick };

export type Draft = {
  name: string;
  script: Pick;
  rows: readonly Row[];
  launch: { grid: boolean; newWindow: boolean };
};

function pickOf(assignment: Assignment | null): Pick {
  if (assignment === null) return { kind: "none" };
  return assignment.scriptId === null
    ? { kind: "missing", name: assignment.name }
    : {
        kind: "script",
        scriptId: assignment.scriptId,
        presetId: assignment.presetId,
        name: assignment.name,
      };
}

export function draftOf(fleet: Fleet, id: SetupId | null): Draft {
  const setup = id === null ? null : setupOf(fleet, id);
  const named = new Map(fleet.accounts.map((account) => [account.id, account.name]));
  const included = (setup?.members ?? []).flatMap((member) => {
    const name = named.get(member.accountId);
    return name === undefined
      ? []
      : [{ accountId: member.accountId, name, on: true, script: pickOf(member.assignment) }];
  });
  const rest = fleet.accounts
    .filter((account) => !included.some((row) => row.accountId === account.id))
    .map((account) => ({
      accountId: account.id,
      name: account.name,
      on: false,
      script: pickOf(null),
    }));
  return {
    name: setup?.name ?? "",
    script: pickOf(setup?.script ?? null),
    rows: [...included, ...rest],
    launch: setup?.launch ?? { grid: false, newWindow: false },
  };
}

export function unlisted(pick: Pick, entries: readonly Entry[]): Option[] {
  switch (pick.kind) {
    case "none":
      return [];
    case "missing":
      return [{ value: "missing", label: `${pick.name} · missing` }];
    case "script":
      return entries.some((entry) => entry.id === pick.scriptId)
        ? []
        : [{ value: pick.scriptId, label: pick.name }];
  }
}

const filled = (pick: Pick, fresh: Pick | undefined): Pick =>
  pick.kind === "missing" && fresh?.kind === "script" ? fresh : pick;

export const hasMissing = (draft: Draft) =>
  draft.script.kind === "missing" || draft.rows.some((row) => row.script.kind === "missing");

export function hydrated(current: Draft, fresh: Draft): Draft {
  const picks = new Map(fresh.rows.map((row) => [row.accountId, row.script]));
  const script = filled(current.script, fresh.script);
  const rows = current.rows.map((row) => {
    const pick = filled(row.script, picks.get(row.accountId));
    return pick === row.script ? row : { ...row, script: pick };
  });
  return script === current.script && rows.every((row, at) => row === current.rows[at])
    ? current
    : { ...current, script, rows };
}

export function reasonOf(draft: Draft): string | null {
  if (draft.name.trim() === "") return "Name the setup";
  const on = draft.rows.filter((row) => row.on);
  if (on.length === 0) return "Add at least one account";
  if (draft.script.kind === "missing") return "Choose a default script";
  const missing = on.find((row) => row.script.kind === "missing");
  return missing === undefined ? null : `Choose a script for ${missing.name}`;
}

function assignment(pick: Pick): SetupDraft["members"][number]["assignment"] {
  return pick.kind === "script" ? { scriptId: pick.scriptId, presetId: pick.presetId } : null;
}

export function wire(draft: Draft): SetupDraft {
  return {
    name: draft.name.trim(),
    scriptId: draft.script.kind === "script" ? draft.script.scriptId : null,
    presetId: draft.script.kind === "script" ? draft.script.presetId : null,
    members: draft.rows
      .filter((row) => row.on)
      .map((row) => ({ accountId: row.accountId, assignment: assignment(row.script) })),
    launch: draft.launch,
  };
}

export function toggled(draft: Draft, accountId: AccountId, on: boolean): Draft {
  const row = draft.rows.find((each) => each.accountId === accountId);
  if (row === undefined || row.on === on) return draft;
  const others = draft.rows.filter((each) => each.accountId !== accountId);
  const split = others.filter((each) => each.on).length;
  return { ...draft, rows: [...others.slice(0, split), { ...row, on }, ...others.slice(split)] };
}

export function moved(draft: Draft, accountId: AccountId, by: -1 | 1): Draft {
  const rows = [...draft.rows];
  const at = rows.findIndex((row) => row.accountId === accountId);
  const here = rows[at];
  const there = rows[at + by];
  if (here === undefined || there === undefined || !here.on || !there.on) return draft;
  rows[at] = there;
  rows[at + by] = here;
  return { ...draft, rows };
}
