import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import { Dialog, DialogBackdrop, DialogClose, DialogContent } from "@ui-sdk/solid/dialog";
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

import { AccountPicker } from "./account-picker.tsx";
import { type Entry, type SetupId } from "./api.ts";
import { keyText, members, setupOf } from "./fleet.ts";
import { recoverFocus, returnFocus, scrollToRow } from "./focus.ts";
import { PresetMenu } from "./preset-menu.tsx";
import { ScriptPicker, shelfOf } from "./script-picker.tsx";
import { ColumnScroller, Scroller } from "./scroller.tsx";
import {
  type Draft,
  type Pick,
  type Step,
  added,
  draftOf,
  hydrated,
  isMissing,
  ordered,
  picked,
  presetsFor,
  pruneMissing,
  reasonOf,
  removed,
  scriptIds,
  wire,
  withPreset,
  withScript,
} from "./setup-draft.ts";
import { Sortable, SortableGrip, SortableItem } from "./sortable.ts";
import type { Keys } from "./targets.ts";
import { Act, Blocked, Icon, LoadProblem, createLibrary, problem, useRemote } from "./ui.tsx";

const LAUNCH = [
  { key: "newWindow", label: "Open in a new window" },
  { key: "grid", label: "Show in grid view" },
] as const;

export function SetupDialog(props: {
  id: SetupId | null;
  onClose: () => void;
  onSaved: (id: SetupId | null) => void;
  onDeleted: () => void;
}) {
  const remote = useRemote();
  const load = createLibrary();
  const lib = createMemo(() => {
    const state = load.state();
    return state?.kind === "ok" ? state.value : null;
  });
  const shelf = createMemo(() => {
    const loaded = lib();
    return loaded === null ? null : shelfOf(loaded);
  });
  const opened = untrack(() => {
    const fleet = remote.fleet();
    const saved = props.id === null ? null : setupOf(remote.unredacted(), props.id);
    return {
      draft: { ...draftOf(fleet, props.id), name: saved?.name ?? "" },
      pool: members(fleet).filter(({ key }) => key.kind === "account"),
      accountsRevision: fleet.accountsRevision,
      instance: fleet.instance,
    };
  });
  const [draft, setDraft] = createSignal<Draft>(opened.draft);
  createEffect(lib, (loaded) => {
    if (loaded !== null) setDraft((current) => pruneMissing(current, loaded.entries));
  });
  let synced = scriptIds(opened.draft);
  createEffect(remote.fleet, (fleet) => {
    const id = props.id;
    if (
      id === null ||
      fleet.instance !== opened.instance ||
      fleet.accountsRevision !== opened.accountsRevision
    )
      return;
    const fresh = draftOf(fleet, id);
    const before = synced;
    setDraft((current) => hydrated(current, fresh, before));
    synced = new Map([...before, ...scriptIds(fresh)]);
  });
  const [error, setError] = createSignal<string | null>(null);
  const [deleting, setDeleting] = createSignal(false);
  const existing = createMemo(() => (props.id === null ? null : setupOf(remote.fleet(), props.id)));
  const doomed = () => (deleting() ? existing() : null);
  const reason = () => reasonOf(draft());

  const update = (change: (current: Draft) => Draft) => {
    setError(null);
    setDraft(change);
  };
  const steps = () => draft().steps;
  const pick = (key: string, change: (pick: Pick) => Pick) =>
    update((current) => picked(current, key, change));
  const chosen = createMemo(
    (): Keys => new Set(draft().members.map((id) => keyText({ kind: "account", id }))),
  );
  const choose = (keys: Keys) =>
    update((current) => ({
      ...current,
      members: opened.pool.flatMap(({ key }) =>
        key.kind === "account" && keys.has(keyText(key)) ? [key.id] : [],
      ),
    }));

  let content: HTMLElement | undefined;
  let saveButton: HTMLElement | undefined;
  const inside = (selector: string) => content?.querySelector<HTMLElement>(selector);
  const finalFocus = returnFocus();
  const add = (entry: Entry) => {
    update((current) => added(current, entry));
    flush();
    scrollToRow(inside(".step-add"));
  };
  const each = (selector: string) => [...(content?.querySelectorAll<HTMLElement>(selector) ?? [])];
  const removeAt = (at: number) => {
    const left = each(".step-remove");
    return left[at] ?? left.at(-1) ?? inside(".step-add");
  };
  const askToDelete = (asking: boolean) => {
    setError(null);
    setDeleting(asking);
    flush();
    inside(asking ? ".setup-keep" : ".setup-delete")?.focus();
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

  return (
    <Dialog
      open
      presentation="auto"
      onOpenChange={(open, { reason }) => {
        if (open) return;
        if (reason === "escape-key" && doomed() !== null) askToDelete(false);
        else props.onClose();
      }}
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent
        ref={(element: HTMLElement) => {
          content = element;
        }}
        class="dialog setup-dialog"
        aria-label={props.id === null ? "New setup" : "Edit setup"}
        initialFocus={
          props.id === null && !matchMedia("(pointer: coarse)").matches ? "auto" : "content"
        }
        finalFocus={finalFocus}
      >
        <div class="dialog-head">
          <Show
            when={!remote.redacting() || props.id === null}
            fallback={
              <p class="setup-alias">
                <span class="dialog-title">{existing()?.name}</span>
                <span class="note">The real name is hidden while Redact is on</span>
              </p>
            }
          >
            <form
              class="setup-title"
              onSubmit={(event) => {
                event.preventDefault();
                saveButton?.click();
              }}
            >
              <label>
                <input
                  class="dialog-title"
                  aria-label="Setup name"
                  placeholder="Setup name"
                  autocomplete="off"
                  value={draft().name}
                  onInput={(event) => {
                    const name = event.currentTarget.value;
                    update((current) => ({ ...current, name }));
                  }}
                />
                <Icon name="pencil" class="small" />
              </label>
            </form>
          </Show>
        </div>
        <Scroller class="columns">
          <section class="steps" aria-labelledby="setup-scripts">
            <div class="column-head">
              <h3 class="field-label" id="setup-scripts">
                Scripts
              </h3>
            </div>
            <ColumnScroller class="step-list" tabindex={-1}>
              <LoadProblem
                state={load.problem()}
                onRetry={load.refresh}
                loading="Loading scripts…"
              />
              <Sortable
                aria-labelledby="setup-scripts"
                value={steps().map((step) => step.key)}
                onValueChange={(keys) => update((current) => ordered(current, keys))}
                itemLabel={(key) => steps().find((step) => step.key === key)?.pick.name ?? ""}
              >
                {(list) => (
                  <For each={ordered(draft(), list.order).steps} keyed={(step: Step) => step.key}>
                    {(step, at) => {
                      const missing = () => isMissing(step().pick) && lib() !== null;
                      const script = () => {
                        const { pick } = step();
                        return pick.kind === "script" ? pick : null;
                      };
                      const presets = () => presetsFor(step().pick, lib()?.entries ?? []);
                      const preset = () => script()?.preset?.id ?? null;
                      const hasPresets = () => presets().length > 0 || preset() !== null;
                      return (
                        <SortableItem class="step-row" value={step().key}>
                          <span class="step-place">
                            <span class="step-index tnum">{at() + 1}</span>
                            <Show when={steps().length > 1}>
                              <SortableGrip
                                class="step-grip"
                                aria-label={`Reorder step ${at() + 1}`}
                              >
                                <Icon name="grip" />
                              </SortableGrip>
                            </Show>
                          </span>
                          <ScriptPicker
                            class="step-script"
                            label={`Step ${at() + 1} script`}
                            shelf={shelf()}
                            value={script()?.scriptId ?? null}
                            invalid={missing()}
                            onPick={(entry) =>
                              pick(step().key, (current) => withScript(current, entry))
                            }
                          >
                            <span class="step-name">{step().pick.name}</span>
                            <Show when={missing()}>
                              <span class="error">Missing</span>
                            </Show>
                            <Icon name="down" class="small" />
                          </ScriptPicker>
                          <Show when={hasPresets()}>
                            <PresetMenu
                              label={`Step ${at() + 1} presets`}
                              presets={presets()}
                              value={preset()}
                              edited={false}
                              onChange={(id) => {
                                const chosen = presets().find((preset) => preset.id === id);
                                pick(step().key, (current) => withPreset(current, chosen ?? null));
                                flush();
                                if (!hasPresets()) each(".step-script")[at()]?.focus();
                              }}
                            />
                          </Show>
                          <Act
                            variant="ghost"
                            class="icon step-remove"
                            offline
                            label={`Remove step ${at() + 1}`}
                            onPress={() => update((current) => removed(current, step().key))}
                            next={() => removeAt(at())}
                          >
                            <Icon name="close" />
                          </Act>
                        </SortableItem>
                      );
                    }}
                  </For>
                )}
              </Sortable>
              <ScriptPicker
                class="step-add"
                label="Add script"
                shelf={shelf()}
                value={null}
                onPick={add}
              >
                <span class="step-place">
                  <Icon name="plus" />
                </span>
                Add script
              </ScriptPicker>
            </ColumnScroller>
            <fieldset class="launch">
              <legend class="field-label">On your Mac</legend>
              <For each={LAUNCH}>
                {({ key, label }) => (
                  <label class="check">
                    <Checkbox
                      class="checkbox"
                      checked={draft().launch[key]}
                      onCheckedChange={(checked) =>
                        update((current) => ({
                          ...current,
                          launch: { ...current.launch, [key]: checked === true },
                        }))
                      }
                    >
                      <CheckboxIndicator class="checkbox-mark">
                        <Icon name="check" />
                      </CheckboxIndicator>
                    </Checkbox>
                    <span>{label}</span>
                  </label>
                )}
              </For>
            </fieldset>
          </section>
          <AccountPicker
            pool={opened.pool}
            picked={chosen()}
            onPick={choose}
            empty="Add accounts in Manager on your Mac."
          />
        </Scroller>
        <div class="dialog-foot">
          <Show when={existing() !== null && !deleting()}>
            <Button
              class="btn danger-text setup-delete"
              data-variant="ghost"
              onClick={() => askToDelete(true)}
            >
              Delete
            </Button>
          </Show>
          <div class="why" id="setup-why">
            <Show when={error()}>
              {(text) => (
                <p class="error" role="alert">
                  {text()}
                </p>
              )}
            </Show>
            <Show
              when={doomed()}
              fallback={<Show when={reason()}>{(text) => <p>{text()}</p>}</Show>}
            >
              {(setup) => <p>Delete {setup().name}? Its accounts stay in Mira.</p>}
            </Show>
            <Blocked class="" />
          </div>
          <Show
            when={doomed()}
            fallback={
              <Act
                variant="primary"
                onPress={save}
                describedBy="setup-why"
                disabled={reason() !== null}
                ref={(element) => {
                  saveButton = element;
                }}
              >
                {props.id === null ? "Create setup" : "Save"}
              </Act>
            }
          >
            <Button
              class="btn setup-keep"
              ref={recoverFocus()}
              data-variant="ghost"
              aria-describedby="setup-why"
              onClick={() => askToDelete(false)}
            >
              Keep setup
            </Button>
            <Act variant="danger" onPress={remove} describedBy="setup-why">
              Delete setup
            </Act>
          </Show>
        </div>
        <DialogClose class="btn icon dialog-close" data-variant="ghost" aria-label="Close">
          <Icon name="close" />
        </DialogClose>
      </DialogContent>
    </Dialog>
  );
}
