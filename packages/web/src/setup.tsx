import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  flush,
  onCleanup,
  untrack,
} from "solid-js";

import { type AccountId, type SetupId, library } from "./api.ts";
import { setupOf } from "./fleet.ts";
import { keepFocusInOrder, returnFocus } from "./focus.ts";
import { scriptOptions } from "./library.ts";
import { Scroller } from "./scroller.tsx";
import { Select } from "./select.tsx";
import {
  type Draft,
  type Pick,
  type Row,
  type Step,
  added,
  draftOf,
  hasMissing,
  hydrated,
  isMissing,
  moved,
  picked,
  presetOptions,
  pruneMissing,
  reasonOf,
  removed,
  toggled,
  unlisted,
  wire,
  withPreset,
  withScript,
} from "./setup-draft.ts";
import { Act, Blocked, Icon, LoadProblem, createLoad, problem, useRemote } from "./ui.tsx";

const scriptOf = (pick: Pick) =>
  pick.kind === "script" ? pick.scriptId : isMissing(pick) ? "missing" : "";

const presetOf = (pick: Pick) => (pick.kind === "script" ? (pick.preset?.id ?? "") : "");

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
    const saved = props.id === null ? null : setupOf(remote.unredacted(), props.id);
    return {
      draft: { ...draftOf(fleet, props.id), name: saved?.name ?? "" },
      accountsRevision: fleet.accountsRevision,
      instance: fleet.instance,
    };
  });
  const [draft, setDraft] = createSignal<Draft>(opened.draft);
  createEffect(load.state, (state) => {
    if (state?.kind === "ok") {
      setDraft((current) => pruneMissing(current, state.value.entries));
    }
  });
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
  const scripts = createMemo(() => scriptOptions(entries()));

  const update = (change: (current: Draft) => Draft) => {
    setError(null);
    setDraft(change);
  };
  const toggle = (accountId: AccountId, on: boolean) =>
    update((current) => toggled(current, accountId, on));

  const steps = () => draft().steps;
  const finalFocus = returnFocus();
  keepFocusInOrder(".step-list", () => steps().map((step) => step.key));
  const move = (key: number, by: -1 | 1) => update((current) => moved(current, key, by));
  const pick = (key: number, change: (pick: Pick) => Pick) =>
    update((current) => picked(current, key, change));
  const add = () => {
    update(added);
    flush();
    document.querySelector<HTMLElement>(".step-row:last-child button")?.focus();
  };
  const reorder = (event: KeyboardEvent, key: number) => {
    if (!event.altKey || steps().length < 2) return;
    if (event.target instanceof Element && event.target.closest('[role="listbox"]') !== null)
      return;
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    move(key, event.key === "ArrowUp" ? -1 : 1);
  };
  const removeAt = (at: number) => {
    const left = document.querySelectorAll<HTMLElement>(".step-remove");
    return left[at] ?? left[left.length - 1] ?? document.querySelector<HTMLElement>(".step-add");
  };

  let shown = true;
  onCleanup(() => {
    shown = false;
  });
  const save = async () => {
    const setupId = props.id;
    const { accountsRevision, instance } = opened;
    const setup = wire(draft());
    const sent = await remote.send(
      setupId === null
        ? { type: "create_setup", accountsRevision, setup }
        : { type: "update_setup", setupId, accountsRevision, setup },
      instance,
    );
    if (!shown) return;
    setError(problem(sent));
    if (sent.kind === "refused" && sent.status === 422) load.retry();
    if (sent.kind === "ok") props.onSaved(setupId ?? sent.setupId);
  };
  const remove = async () => {
    const setupId = props.id;
    if (setupId === null) return;
    const { accountsRevision, instance } = opened;
    const sent = await remote.send({ type: "delete_setup", setupId, accountsRevision }, instance);
    if (!shown) return;
    setError(problem(sent));
    if (sent.kind === "ok") props.onDeleted();
  };

  const included = () => draft().rows.filter((row) => row.on);

  return (
    <Dialog
      open
      presentation="auto"
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent class="dialog mid setup-dialog" finalFocus={finalFocus}>
        <div class="dialog-head">
          <DialogTitle class="dialog-title">
            {props.id === null ? "New setup" : "Edit setup"}
          </DialogTitle>
          <DialogClose class="btn icon" data-variant="ghost" aria-label="Close">
            <Icon name="close" />
          </DialogClose>
        </div>
        <Scroller class="dialog-scroll">
          <form
            class="form"
            onSubmit={(event) => {
              event.preventDefault();
              if (reason() === null) void save();
            }}
          >
            <Show
              when={!remote.redacting() || props.id === null}
              fallback={
                <div class="field">
                  <span class="field-label">Name</span>
                  <span class="muted">Hidden while Redact is on</span>
                </div>
              }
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
            </Show>
            <LoadProblem state={load.state()} onRetry={load.retry} loading="Loading scripts…" />
            <fieldset class="field-group">
              <legend class="field-label">Scripts</legend>
              <Show when={steps().length > 0}>
                <ol class="step-list">
                  <For each={steps()} keyed={(step: Step) => step.key}>
                    {(step, at) => (
                      <li
                        class="step-row"
                        // Captured, because the select's trigger opens its list on Alt+ArrowDown.
                        ref={(li) =>
                          li.addEventListener(
                            "keydown",
                            (event) => reorder(event, step().key),
                            true,
                          )
                        }
                      >
                        <span class="step-index muted tnum">{at() + 1}</span>
                        <Select
                          label={`Step ${at() + 1} script`}
                          hideLabel
                          placeholder="Choose a script"
                          invalid={isMissing(step().pick) && load.state()?.kind === "ok"}
                          value={scriptOf(step().pick)}
                          options={[...unlisted(step().pick, entries()), ...scripts()]}
                          onChange={(value) =>
                            pick(step().key, (current) => withScript(current, entries(), value))
                          }
                        />
                        <div class="step-inputs">
                          <Select
                            label={`Step ${at() + 1} inputs`}
                            hideLabel
                            disabled={step().pick.kind !== "script"}
                            value={presetOf(step().pick)}
                            options={presetOptions(step().pick, entries())}
                            onChange={(value) =>
                              pick(step().key, (current) => withPreset(current, entries(), value))
                            }
                          />
                        </div>
                        <span class="step-tools">
                          <Show when={steps().length > 1}>
                            <Act
                              variant="ghost"
                              class="icon"
                              offline
                              label={`Move step ${at() + 1} up`}
                              shortcut="alt+arrowup"
                              disabled={at() === 0}
                              onPress={() => move(step().key, -1)}
                            >
                              <Icon name="up" />
                            </Act>
                            <Act
                              variant="ghost"
                              class="icon"
                              offline
                              label={`Move step ${at() + 1} down`}
                              shortcut="alt+arrowdown"
                              disabled={at() === steps().length - 1}
                              onPress={() => move(step().key, 1)}
                            >
                              <Icon name="down" />
                            </Act>
                          </Show>
                          <Act
                            variant="ghost"
                            class="icon step-remove"
                            offline
                            label={`Remove step ${at() + 1}`}
                            onPress={() => update((current) => removed(current, step().key))}
                            next={() => removeAt(at())}
                          >
                            <Icon name="trash" />
                          </Act>
                        </span>
                      </li>
                    )}
                  </For>
                </ol>
              </Show>
              <Act class="step-add" offline onPress={add}>
                <Icon name="plus" />
                Add script
              </Act>
            </fieldset>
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
                  {(row) => (
                    <li data-off={row().on ? undefined : ""}>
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
        </Scroller>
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
          <Blocked class="why" />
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
