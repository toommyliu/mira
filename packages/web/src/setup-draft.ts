import type {
  AccountId,
  Entry,
  Fleet,
  Preset,
  PresetId,
  ScriptId,
  SetupId,
  SetupStep,
} from "./api.ts";
import type { SetupDraft } from "./commands.ts";
import { setupOf } from "./fleet.ts";

type Known = {
  scriptId: ScriptId;
  name: string;
  preset: { id: PresetId; name: string | null } | null;
};

export type Pick =
  | ({ kind: "script" } & Known)
  | ({ kind: "stale" } & Known)
  | { kind: "missing"; name: string };

export const isMissing = (pick: Pick) => pick.kind === "missing" || pick.kind === "stale";

export type Step = { key: string; pick: Pick };

export type Draft = {
  name: string;
  steps: readonly Step[];
  nextKey: number;
  members: readonly AccountId[];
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
  const steps = (setup?.steps ?? []).map((step, at) => ({ key: String(at), pick: pickOf(step) }));
  const members = new Set(setup?.members);
  return {
    name: setup?.name ?? "",
    steps,
    nextKey: steps.length,
    members: fleet.accounts.flatMap(({ id }) => (members.has(id) ? [id] : [])),
    launch: setup?.launch ?? { grid: false, newWindow: false },
  };
}

export function presetsFor(pick: Pick, entries: readonly Entry[]): readonly Preset[] {
  if (pick.kind !== "script") return [];
  const entry = entries.find((each) => each.id === pick.scriptId);
  if (entry !== undefined) return entry.presets;
  const saved = pick.preset;
  return saved === null || saved.name === null ? [] : [{ id: saved.id, name: saved.name }];
}

const using = ({ id, name }: Entry): Pick => ({
  kind: "script",
  scriptId: id,
  name,
  preset: null,
});

export function withScript(pick: Pick, entry: Entry): Pick {
  return pick.kind === "script" && pick.scriptId === entry.id ? pick : using(entry);
}

export function withPreset(pick: Pick, preset: Preset | null): Pick {
  return pick.kind === "script" ? { ...pick, preset } : pick;
}

export const scriptIds = (draft: Draft): ReadonlyMap<string, ScriptId> =>
  new Map(
    draft.steps.flatMap(({ key, pick }) =>
      pick.kind === "missing" ? [] : [[key, pick.scriptId] as const],
    ),
  );

export function hydrated(
  current: Draft,
  fresh: Draft,
  synced: ReadonlyMap<string, ScriptId> = new Map(),
): Draft {
  const found = new Map(
    fresh.steps.flatMap(({ key, pick }) => (pick.kind === "script" ? [[key, pick]] : [])),
  );
  const steps = current.steps.map((step) => {
    const { key, pick } = step;
    const next = found.get(key);
    if (next === undefined) return step;
    if (pick.kind === "missing") return { ...step, pick: next };
    if (pick.scriptId !== synced.get(key) || pick.scriptId === next.scriptId) return step;
    return { ...step, pick: { ...next, preset: pick.preset } };
  });
  return steps.every((step, at) => step === current.steps[at]) ? current : { ...current, steps };
}

export function pruneMissing(draft: Draft, entries: readonly Entry[]): Draft {
  const names = new Map(entries.map(({ id, name }) => [id, name]));
  const steps = draft.steps.map((step): Step => {
    const { pick } = step;
    if (pick.kind === "missing") return step;
    const name = names.get(pick.scriptId);
    if (pick.kind === "script")
      return name === undefined ? { ...step, pick: { ...pick, kind: "stale" } } : step;
    return name === undefined ? step : { ...step, pick: { ...pick, kind: "script", name } };
  });
  return steps.every((step, at) => step === draft.steps[at]) ? draft : { ...draft, steps };
}

export function reasonOf(draft: Draft): string | null {
  if (draft.name.trim() === "") return "Name the setup";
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
    members: draft.members,
    launch: draft.launch,
  };
}

export function added(draft: Draft, entry: Entry): Draft {
  return {
    ...draft,
    steps: [...draft.steps, { key: String(draft.nextKey), pick: using(entry) }],
    nextKey: draft.nextKey + 1,
  };
}

export function removed(draft: Draft, key: string): Draft {
  return { ...draft, steps: draft.steps.filter((step) => step.key !== key) };
}

export function picked(draft: Draft, key: string, change: (pick: Pick) => Pick): Draft {
  return {
    ...draft,
    steps: draft.steps.map((step) =>
      step.key === key ? { ...step, pick: change(step.pick) } : step,
    ),
  };
}

export function ordered(draft: Draft, keys: readonly string[]): Draft {
  return {
    ...draft,
    steps: keys.flatMap((key) => draft.steps.find((step) => step.key === key) ?? []),
  };
}
