import type { AccountId, Entry, Fleet, PresetId, ScriptId, SetupId, SetupStep } from "./api.ts";
import type { SetupDraft } from "./commands.ts";
import { setupOf } from "./fleet.ts";
import type { Option } from "./select.tsx";

export type Pick =
  | { kind: "none" }
  | {
      kind: "script";
      scriptId: ScriptId;
      name: string;
      preset: { id: PresetId; name: string | null } | null;
    }
  | { kind: "missing"; name: string }
  | { kind: "stale"; name: string };

export const isMissing = (pick: Pick) => pick.kind === "missing" || pick.kind === "stale";

export type Step = { key: number; pick: Pick };

export type Row = { accountId: AccountId; name: string; on: boolean };

export type Draft = {
  name: string;
  steps: readonly Step[];
  nextKey: number;
  rows: readonly Row[];
  launch: { grid: boolean; newWindow: boolean };
};

function pickOf(step: SetupStep): Pick {
  return step.scriptId === null
    ? { kind: "missing", name: step.name }
    : {
        kind: "script",
        scriptId: step.scriptId,
        name: step.name,
        preset: step.presetId === null ? null : { id: step.presetId, name: step.presetName },
      };
}

export function draftOf(fleet: Fleet, id: SetupId | null): Draft {
  const setup = id === null ? null : setupOf(fleet, id);
  const steps = (setup?.steps ?? []).map((step, key) => ({ key, pick: pickOf(step) }));
  const members = new Set(setup?.members);
  return {
    name: setup?.name ?? "",
    steps,
    nextKey: steps.length,
    rows: fleet.accounts.map(({ id, name }) => ({ accountId: id, name, on: members.has(id) })),
    launch: setup?.launch ?? { grid: false, newWindow: false },
  };
}

export function unlisted(pick: Pick, entries: readonly Entry[]): Option[] {
  switch (pick.kind) {
    case "none":
      return [];
    case "missing":
    case "stale":
      return [{ value: "missing", label: `${pick.name} · missing` }];
    case "script":
      return entries.some((entry) => entry.id === pick.scriptId)
        ? []
        : [{ value: pick.scriptId, label: pick.name }];
  }
}

const presetsOf = (pick: Pick, entries: readonly Entry[]) =>
  pick.kind === "script"
    ? (entries.find((entry) => entry.id === pick.scriptId)?.presets ?? [])
    : [];

export function presetOptions(pick: Pick, entries: readonly Entry[]): Option[] {
  const presets = presetsOf(pick, entries);
  const saved = pick.kind === "script" ? pick.preset : null;
  const missing = saved !== null && !presets.some((preset) => preset.id === saved.id);
  return [
    { value: "", label: "Current inputs" },
    ...(missing ? [{ value: saved.id, label: saved.name ?? "Missing preset" }] : []),
    ...presets.map((preset) => ({ value: preset.id, label: preset.name })),
  ];
}

export function withScript(pick: Pick, entries: readonly Entry[], value: string): Pick {
  const entry = entries.find((each) => each.id === value);
  if (entry === undefined || (pick.kind === "script" && pick.scriptId === entry.id)) return pick;
  return { kind: "script", scriptId: entry.id, name: entry.name, preset: null };
}

export function withPreset(pick: Pick, entries: readonly Entry[], value: string): Pick {
  if (pick.kind !== "script" || pick.preset?.id === value) return pick;
  return { ...pick, preset: presetsOf(pick, entries).find((each) => each.id === value) ?? null };
}

export const hasMissing = (draft: Draft) =>
  draft.steps.some((step) => step.pick.kind === "missing");

export function hydrated(current: Draft, fresh: Draft): Draft {
  const found = new Map(
    fresh.steps.flatMap(({ key, pick }) => (pick.kind === "script" ? [[key, pick]] : [])),
  );
  const steps = current.steps.map((step) => {
    const pick = step.pick.kind === "missing" ? found.get(step.key) : undefined;
    return pick === undefined ? step : { ...step, pick };
  });
  return steps.every((step, at) => step === current.steps[at]) ? current : { ...current, steps };
}

export function pruneMissing(draft: Draft, entries: readonly Entry[]): Draft {
  const known = new Set(entries.map((entry) => entry.id));
  const steps = draft.steps.map((step) =>
    step.pick.kind === "script" && !known.has(step.pick.scriptId)
      ? { ...step, pick: { kind: "stale" as const, name: step.pick.name } }
      : step,
  );
  return steps.every((step, at) => step === draft.steps[at]) ? draft : { ...draft, steps };
}

export function reasonOf(draft: Draft): string | null {
  if (draft.name.trim() === "") return "Name the setup";
  if (draft.steps.some((step) => step.pick.kind === "none"))
    return "Choose a script for every step";
  return draft.steps.some((step) => isMissing(step.pick))
    ? "Replace missing scripts before saving"
    : null;
}

export function wire(draft: Draft): SetupDraft {
  return {
    name: draft.name.trim(),
    steps: draft.steps.flatMap(({ pick }) =>
      pick.kind === "script"
        ? [{ scriptId: pick.scriptId, presetId: pick.preset?.id ?? null }]
        : [],
    ),
    members: draft.rows.filter((row) => row.on).map((row) => row.accountId),
    launch: draft.launch,
  };
}

export function toggled(draft: Draft, accountId: AccountId, on: boolean): Draft {
  return {
    ...draft,
    rows: draft.rows.map((row) => (row.accountId === accountId ? { ...row, on } : row)),
  };
}

export function added(draft: Draft): Draft {
  return {
    ...draft,
    steps: [...draft.steps, { key: draft.nextKey, pick: { kind: "none" } }],
    nextKey: draft.nextKey + 1,
  };
}

export function removed(draft: Draft, key: number): Draft {
  return { ...draft, steps: draft.steps.filter((step) => step.key !== key) };
}

export function picked(draft: Draft, key: number, change: (pick: Pick) => Pick): Draft {
  return {
    ...draft,
    steps: draft.steps.map((step) =>
      step.key === key ? { ...step, pick: change(step.pick) } : step,
    ),
  };
}

export function moved(draft: Draft, key: number, by: -1 | 1): Draft {
  const steps = [...draft.steps];
  const at = steps.findIndex((step) => step.key === key);
  const here = steps[at];
  const there = steps[at + by];
  if (here === undefined || there === undefined) return draft;
  steps[at] = there;
  steps[at + by] = here;
  return { ...draft, steps };
}
