import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { For, Show, createMemo, createSignal, untrack } from "solid-js";

import {
  type AccountId,
  type Assignment,
  type Entry,
  type Fleet,
  type PresetId,
  type ScriptId,
  type SetupId,
  library,
} from "./api.ts";
import type { SetupDraft } from "./commands.ts";
import { setupOf } from "./fleet.ts";
import { folders } from "./library.ts";
import { Act, Icon, LoadProblem, createLoad, problem, useRemote } from "./ui.tsx";

type Pick =
  | { kind: "none" }
  | { kind: "script"; scriptId: ScriptId; presetId: PresetId | null; name: string }
  | { kind: "missing"; name: string };

type Row = { accountId: AccountId; name: string; on: boolean; script: Pick };

type Draft = {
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

function draftOf(fleet: Fleet, id: SetupId | null): Draft {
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

function reasonOf(draft: Draft): string | null {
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

function wire(draft: Draft): SetupDraft {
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

const presetOf = (pick: Pick) => (pick.kind === "script" ? pick.presetId : null);

const valueOf = (pick: Pick) =>
  pick.kind === "script" ? pick.scriptId : pick.kind === "missing" ? "missing" : "";

export function SetupDialog(props: {
  id: SetupId | null;
  onClose: () => void;
  onSaved: (id: SetupId | null) => void;
  onDeleted: () => void;
}) {
  const remote = useRemote();
  const load = createLoad(
    () => true,
    () => library(remote.token),
  );
  const entries = () => {
    const state = load.state();
    return state?.kind === "ok" ? state.value.entries : [];
  };
  const opened = untrack(() => {
    const fleet = remote.fleet();
    return {
      draft: draftOf(fleet, props.id),
      accountsRevision: fleet.accountsRevision,
      instance: fleet.instance,
    };
  });
  const [draft, setDraft] = createSignal<Draft>(opened.draft);
  const [error, setError] = createSignal<string | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  const existing = createMemo(() => (props.id === null ? null : setupOf(remote.fleet(), props.id)));
  const reason = () => reasonOf(draft());
  const entry = (id: ScriptId) => entries().find((each) => each.id === id) ?? null;

  const choose = (raw: string, previous: Pick): Pick => {
    if (raw === "") return { kind: "none" };
    if (raw === "missing") return previous;
    const found = entries().find((each) => each.id === raw);
    if (found === undefined) return previous;
    return previous.kind === "script" && previous.scriptId === found.id
      ? previous
      : { kind: "script", scriptId: found.id, presetId: null, name: found.name };
  };
  const update = (change: (current: Draft) => Draft) => {
    setError(null);
    setDraft(change);
  };
  const setRow = (accountId: AccountId, change: (row: Row) => Row) =>
    update((current) => ({
      ...current,
      rows: current.rows.map((row) => (row.accountId === accountId ? change(row) : row)),
    }));
  const toggle = (accountId: AccountId, on: boolean) =>
    update((current) => {
      const row = current.rows.find((each) => each.accountId === accountId);
      if (row === undefined || row.on === on) return current;
      const others = current.rows.filter((each) => each.accountId !== accountId);
      const split = others.filter((each) => each.on).length;
      return {
        ...current,
        rows: [...others.slice(0, split), { ...row, on }, ...others.slice(split)],
      };
    });
  const move = (accountId: AccountId, by: -1 | 1) =>
    update((current) => {
      const rows = [...current.rows];
      const at = rows.findIndex((row) => row.accountId === accountId);
      const to = at + by;
      const here = rows[at];
      const there = rows[to];
      if (here === undefined || there === undefined || !there.on) return current;
      rows[at] = there;
      rows[to] = here;
      return { ...current, rows };
    });

  const save = async () => {
    const { accountsRevision, instance } = opened;
    const setup = wire(draft());
    const sent = await remote.send(
      props.id === null
        ? { type: "create_setup", accountsRevision, setup }
        : { type: "update_setup", setupId: props.id, accountsRevision, setup },
      instance,
    );
    setError(problem(sent));
    if (sent.kind === "ok") props.onSaved(props.id ?? sent.setupId);
  };
  const remove = async () => {
    if (props.id === null) return;
    const sent = await remote.send(
      { type: "delete_setup", setupId: props.id, accountsRevision: opened.accountsRevision },
      opened.instance,
    );
    setError(problem(sent));
    if (sent.kind === "ok") props.onDeleted();
  };

  const included = () => draft().rows.filter((row) => row.on);
  const presets = () => {
    const current = draft().script;
    return current.kind === "script" ? (entry(current.scriptId)?.presets ?? []) : [];
  };

  return (
    <Dialog
      open
      presentation="auto"
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent class="dialog mid setup-dialog">
        <div class="dialog-head">
          <DialogTitle class="dialog-title">
            {props.id === null ? "New setup" : "Edit setup"}
          </DialogTitle>
          <DialogClose class="btn icon" data-variant="ghost" aria-label="Close">
            <Icon name="close" />
          </DialogClose>
        </div>
        <form
          class="dialog-scroll form"
          onSubmit={(event) => {
            event.preventDefault();
            if (reason() === null) void save();
          }}
        >
          <label class="field">
            <span class="field-label">Name</span>
            <input
              class="input"
              value={draft().name}
              placeholder="Daily quests"
              onInput={(event) => {
                const name = event.currentTarget.value;
                update((current) => ({ ...current, name }));
              }}
            />
          </label>
          <LoadProblem state={load.state()} onRetry={load.retry} loading="Loading scripts…" />
          <div class="row2">
            <label class="field">
              <span class="field-label">Default script</span>
              <select
                class="input"
                value={valueOf(draft().script)}
                onChange={(event) => {
                  const raw = event.currentTarget.value;
                  update((current) => ({ ...current, script: choose(raw, current.script) }));
                }}
              >
                <option value="" selected={draft().script.kind === "none"}>
                  None
                </option>
                <ScriptOptions entries={entries()} current={draft().script} />
              </select>
            </label>
            <label class="field">
              <span class="field-label">Inputs</span>
              <select
                class="input"
                disabled={draft().script.kind !== "script"}
                value={presetOf(draft().script) ?? ""}
                onChange={(event) => {
                  const raw = event.currentTarget.value;
                  update((current) => {
                    const script = current.script;
                    if (script.kind !== "script") return current;
                    const preset = presets().find((each) => each.id === raw);
                    return { ...current, script: { ...script, presetId: preset?.id ?? null } };
                  });
                }}
              >
                <option value="" selected={presetOf(draft().script) === null}>
                  Saved inputs
                </option>
                <For each={presets()}>
                  {(preset) => (
                    <option value={preset.id} selected={presetOf(draft().script) === preset.id}>
                      {preset.name}
                    </option>
                  )}
                </For>
              </select>
            </label>
          </div>
          <fieldset class="field-group">
            <legend class="field-label">Window</legend>
            <label class="check">
              <Checkbox
                class="checkbox"
                checked={draft().launch.newWindow}
                onCheckedChange={(checked) =>
                  update((current) => ({
                    ...current,
                    launch: { ...current.launch, newWindow: checked === true },
                  }))
                }
              >
                <CheckboxIndicator class="checkbox-mark">
                  <Icon name="check" />
                </CheckboxIndicator>
              </Checkbox>
              <span>Open in a new window</span>
            </label>
            <label class="check">
              <Checkbox
                class="checkbox"
                checked={draft().launch.grid}
                onCheckedChange={(checked) =>
                  update((current) => ({
                    ...current,
                    launch: { ...current.launch, grid: checked === true },
                  }))
                }
              >
                <CheckboxIndicator class="checkbox-mark">
                  <Icon name="check" />
                </CheckboxIndicator>
              </Checkbox>
              <span>Show in grid view</span>
            </label>
          </fieldset>
          <fieldset class="field-group">
            <legend class="field-label">
              Accounts{" "}
              <span class="muted tnum">
                · {included().length} of {draft().rows.length}
              </span>
            </legend>
            <ul class="member-list">
              <For each={draft().rows} keyed={(row: Row) => row.accountId}>
                {(row, at) => (
                  <li
                    class="member-row"
                    data-off={row().on ? undefined : ""}
                    onKeyDown={(event) => {
                      if (!event.altKey || !row().on) return;
                      if (event.key === "ArrowUp") {
                        event.preventDefault();
                        move(row().accountId, -1);
                      }
                      if (event.key === "ArrowDown") {
                        event.preventDefault();
                        move(row().accountId, 1);
                      }
                    }}
                  >
                    <label class="check member-name">
                      <Checkbox
                        class="checkbox"
                        checked={row().on}
                        onCheckedChange={(checked) => toggle(row().accountId, checked === true)}
                      >
                        <CheckboxIndicator class="checkbox-mark">
                          <Icon name="check" />
                        </CheckboxIndicator>
                      </Checkbox>
                      <span>{row().name}</span>
                    </label>
                    <select
                      class="input"
                      disabled={!row().on}
                      aria-label={`Script for ${row().name}`}
                      value={valueOf(row().script)}
                      onChange={(event) => {
                        const raw = event.currentTarget.value;
                        setRow(row().accountId, (current) => ({
                          ...current,
                          script: choose(raw, current.script),
                        }));
                      }}
                    >
                      <option value="" selected={row().script.kind === "none"}>
                        Setup default
                      </option>
                      <ScriptOptions entries={entries()} current={row().script} />
                    </select>
                    <span class="member-move">
                      <Show when={row().on}>
                        <Act
                          variant="ghost"
                          class="icon"
                          offline
                          label="Move up (⌥↑)"
                          reason={at() === 0 ? "Already first" : null}
                          onPress={() => move(row().accountId, -1)}
                        >
                          <Icon name="up" />
                        </Act>
                        <Act
                          variant="ghost"
                          class="icon"
                          offline
                          label="Move down (⌥↓)"
                          reason={at() === included().length - 1 ? "Already last" : null}
                          onPress={() => move(row().accountId, 1)}
                        >
                          <Icon name="down" />
                        </Act>
                      </Show>
                    </span>
                  </li>
                )}
              </For>
            </ul>
          </fieldset>
          <Show when={error()}>
            {(text) => (
              <p class="error" role="alert">
                {text()}
              </p>
            )}
          </Show>
        </form>
        <div class="dialog-foot">
          <Show when={existing()}>
            {(setup) => (
              <Show
                when={deleting()}
                fallback={
                  <Button
                    class="btn danger-text"
                    data-variant="ghost"
                    onClick={() => setDeleting(true)}
                  >
                    Delete
                  </Button>
                }
              >
                <span class="danger-confirm">Delete {setup().name}?</span>
                <Act variant="danger" onPress={remove}>
                  Delete
                </Act>
                <Button class="btn" data-variant="ghost" onClick={() => setDeleting(false)}>
                  Keep
                </Button>
              </Show>
            )}
          </Show>
          <span class="grow" />
          <DialogClose class="btn" data-variant="ghost">
            Cancel
          </DialogClose>
          <Act variant="primary" onPress={save} reason={reason()}>
            {props.id === null ? "Create setup" : "Save"}
          </Act>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function ScriptOptions(props: { entries: readonly Entry[]; current: Pick }) {
  const chosen = () => (props.current.kind === "script" ? props.current.scriptId : null);
  const known = () => {
    const current = props.current;
    return (
      current.kind !== "script" || props.entries.some((entry) => entry.id === current.scriptId)
    );
  };
  return (
    <>
      <Show when={props.current.kind === "missing" ? props.current : null}>
        {(missing) => (
          <option value="missing" selected>
            {missing().name} · missing
          </option>
        )}
      </Show>
      <Show when={!known() && props.current.kind === "script" ? props.current : null}>
        {(current) => (
          <option value={current().scriptId} selected>
            {current().name}
          </option>
        )}
      </Show>
      <For each={folders(props.entries)}>
        {(group) => (
          <Show
            when={group.folder}
            fallback={
              <For each={group.entries}>
                {(entry) => (
                  <option value={entry.id} selected={chosen() === entry.id}>
                    {entry.name}
                  </option>
                )}
              </For>
            }
          >
            {(folder) => (
              <optgroup label={folder()}>
                <For each={group.entries}>
                  {(entry) => (
                    <option value={entry.id} selected={chosen() === entry.id}>
                      {entry.name}
                    </option>
                  )}
                </For>
              </optgroup>
            )}
          </Show>
        )}
      </For>
    </>
  );
}
