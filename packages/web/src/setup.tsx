import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { For, Show, createEffect, createMemo, createSignal, untrack } from "solid-js";

import { type AccountId, type ScriptId, type SetupId, library } from "./api.ts";
import { setupOf } from "./fleet.ts";
import { scriptOptions } from "./library.ts";
import { Select } from "./select.tsx";
import {
  type Draft,
  type Pick,
  type Row,
  draftOf,
  hasMissing,
  hydrated,
  moved,
  reasonOf,
  toggled,
  unlisted,
  wire,
} from "./setup-draft.ts";
import { Act, Icon, LoadProblem, createLoad, problem, useRemote } from "./ui.tsx";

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
  createEffect(remote.fleet, (fleet) => {
    const id = props.id;
    if (
      id === null ||
      fleet.instance !== opened.instance ||
      fleet.accountsRevision !== opened.accountsRevision ||
      !hasMissing(untrack(draft))
    )
      return;
    const fresh = draftOf(fleet, id);
    setDraft((current) => hydrated(current, fresh));
  });
  const [error, setError] = createSignal<string | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  const existing = createMemo(() => (props.id === null ? null : setupOf(remote.fleet(), props.id)));
  const reason = () => reasonOf(draft());
  const entry = (id: ScriptId) => entries().find((each) => each.id === id) ?? null;
  const scripts = createMemo(() => scriptOptions(entries()));
  const choices = (none: string, pick: Pick) => [
    { value: "", label: none },
    ...unlisted(pick, entries()),
    ...scripts(),
  ];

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
    update((current) => toggled(current, accountId, on));
  const move = (accountId: AccountId, by: -1 | 1) =>
    update((current) => moved(current, accountId, by));
  const reorder = (event: KeyboardEvent, row: Row) => {
    if (!event.altKey || !row.on) return;
    if (event.target instanceof Element && event.target.closest('[role="listbox"]') !== null)
      return;
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    move(row.accountId, event.key === "ArrowUp" ? -1 : 1);
  };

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
    if (sent.kind === "refused" && sent.status === 422) load.retry();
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
            <div class="field">
              <Select
                label="Default script"
                value={valueOf(draft().script)}
                options={choices("None", draft().script)}
                onChange={(raw) =>
                  update((current) => ({ ...current, script: choose(raw, current.script) }))
                }
              />
            </div>
            <div class="field">
              <Select
                label="Inputs"
                disabled={draft().script.kind !== "script"}
                value={presetOf(draft().script) ?? ""}
                options={[
                  { value: "", label: "Saved inputs" },
                  ...presets().map((preset) => ({ value: preset.id, label: preset.name })),
                ]}
                onChange={(raw) =>
                  update((current) => {
                    const script = current.script;
                    if (script.kind !== "script") return current;
                    const preset = presets().find((each) => each.id === raw);
                    return { ...current, script: { ...script, presetId: preset?.id ?? null } };
                  })
                }
              />
            </div>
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
                    // Captured, because the select's trigger opens its list on Alt+ArrowDown.
                    ref={(li) =>
                      li.addEventListener("keydown", (event) => reorder(event, row()), true)
                    }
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
                    <Select
                      disabled={!row().on}
                      label={`Script for ${row().name}`}
                      hideLabel
                      value={valueOf(row().script)}
                      options={choices("Setup default", row().script)}
                      onChange={(raw) =>
                        setRow(row().accountId, (current) => ({
                          ...current,
                          script: choose(raw, current.script),
                        }))
                      }
                    />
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
