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

export type Pick =
  | {
      kind: "script";
      scriptId: ScriptId;
      name: string;
      preset: { id: PresetId; name: string | null } | null;
    }
  | { kind: "missing"; name: string }
  | { kind: "stale"; name: string };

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
