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
import type { Entry, Fleet, Setup, SetupId } from "./api.ts";
import type { Sent, SetupDraft } from "./commands.ts";
import { names } from "./facts.ts";
import { keyText, members, setupOf } from "./fleet.ts";
import { returnFocus, scrollToRow } from "./focus.ts";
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
import {
  Act,
  Answer,
  Blocked,
  Icon,
  LoadProblem,
  Question,
  createLibrary,
  lastShown,
  problem,
  useRemote,
} from "./ui.tsx";

const LAUNCH = [
  { key: "newWindow", label: "Open in a new window" },
  { key: "grid", label: "Show in grid view" },
] as const;

function changesSince(before: Setup, saved: Setup, fleet: Fleet, draft?: SetupDraft) {
  const changes: string[] = [];
  if (before.name !== saved.name && draft?.name !== saved.name)
    changes.push(`The name is now “${saved.name}”.`);
  const sameSteps =
    draft?.steps.length === saved.steps.length &&
    draft.steps.every(
      ({ scriptId, presetId }, i) =>
        scriptId === saved.steps[i]?.scriptId && presetId === saved.steps[i]?.presetId,
    );
  if (!sameSteps && JSON.stringify(before.steps) !== JSON.stringify(saved.steps)) {
    const scripts = saved.steps.map(({ name, presetId, presetName }) =>
      presetId === null ? name : `${name} (${presetName ?? "Missing preset"})`,
    );
    changes.push(scripts.length ? `It now runs ${scripts.join(" → ")}.` : "It has no scripts now.");
  }
  const members = JSON.stringify(saved.members);
  if (JSON.stringify(before.members) !== members && JSON.stringify(draft?.members) !== members) {
    const picked = new Set(saved.members);
    const accounts = fleet.accounts.filter(({ id }) => picked.has(id)).map(({ name }) => name);
    changes.push(
      accounts.length ? `It now runs on ${names(accounts)}.` : "It has no accounts now.",
    );
  }
  for (const { key, label } of LAUNCH) {
    if (before.launch[key] !== saved.launch[key] && draft?.launch[key] !== saved.launch[key])
      changes.push(`“${label}” is now ${saved.launch[key] ? "on" : "off"}.`);
  }
  return changes.join(" ");
}

export function SetupDialog(props: {
  id: SetupId | null;
  onClose: () => void;
  onSaved: (id: SetupId | null) => void;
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
  const accounts = createMemo(remote.fleet, {
    equals: (a, b) => a.instance === b.instance && a.accountsRevision === b.accountsRevision,
  });
  const instance = untrack(accounts).instance;
  const existing = createMemo(() => (props.id === null ? null : setupOf(accounts(), props.id)));
  const pool = createMemo(() => members(accounts()).filter(({ key }) => key.kind === "account"));
  const initial = untrack(() => draftOf(remote.unredacted(), props.id));
  const [draft, setDraft] = createSignal<Draft>(initial);
  createEffect(lib, (loaded) => {
    if (loaded !== null) setDraft((current) => pruneMissing(current, loaded.entries));
  });
  let baseline = untrack(existing);
  const changes = (next?: SetupDraft) => {
    const saved = existing();
    return baseline && saved && baseline !== saved
      ? changesSince(baseline, saved, accounts(), next)
      : "";
  };
  const edited = createMemo(() => changes() !== "");
  let synced = scriptIds(initial);
  createEffect(remote.fleet, (fleet) => {
    const id = props.id;
    if (id === null || fleet.instance !== instance || untrack(edited)) return;
    const saved = setupOf(fleet, id);
    if (saved === null) return;
    baseline = saved;
    const fresh = draftOf(fleet, id);
    const before = synced;
    setDraft((current) => hydrated(current, fresh, before));
    synced = new Map([...before, ...scriptIds(fresh)]);
  });
  const [error, setError] = createSignal<string | Sent | null>(null);
  const shownError = () => {
    const current = error();
    return current === null || typeof current === "string"
      ? current
      : problem(current, remote.redacting());
  };
  const [review, setReview] = createSignal<{ revision: number; changes: string } | null>(null);
  const reviewing = lastShown(review);
  const reason = createMemo(() => {
    if (accounts().instance !== instance) return "Mira restarted. Reopen the setup to edit it.";
    if (props.id !== null && existing() === null) return "This setup was deleted";
    return reasonOf(draft());
  });

  const update = (change: (current: Draft) => Draft) => {
    setError(null);
    setDraft(change);
  };
  const steps = () => draft().steps;
  const pick = (key: string, change: (pick: Pick) => Pick) =>
    update((current) => picked(current, key, change));
  const pickedAccounts = createMemo(() => draft().members);
  const chosen = createMemo((): Keys => {
    const picked = new Set(pickedAccounts());
    return new Set(
      pool().flatMap(({ key }) =>
        key.kind === "account" && picked.has(key.id) ? [keyText(key)] : [],
      ),
    );
  });
  const choose = (keys: Keys) =>
    update((current) => ({
      ...current,
      members: pool().flatMap(({ key }) =>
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
  let shown = true;
  onCleanup(() => {
    shown = false;
  });
  const save = async (confirmed?: number) => {
    const setupId = props.id;
    const { accountsRevision } = accounts();
    if (reason() !== null) return;
    if (confirmed !== undefined && confirmed !== accountsRevision) {
      setError("The setup changed again. Check the latest changes before saving.");
      return;
    }
    if (chosen().size !== draft().members.length) {
      choose(chosen());
      setError("Some accounts were removed. Check the remaining accounts before saving.");
      return;
    }
    const setup = wire(draft());
    if (setupId !== null && remote.redacting())
      setup.name = setupOf(remote.unredacted(), setupId)?.name ?? setup.name;
    if (confirmed === undefined && edited()) {
      const conflict = changes(setup);
      if (conflict) {
        setReview({ revision: accountsRevision, changes: conflict });
        return;
      }
    }
    const sent = await remote.send(
      setupId === null
        ? { type: "create_setup", accountsRevision, setup }
        : { type: "update_setup", setupId, accountsRevision, setup },
      instance,
    );
    if (!shown) return;
    setError(
      sent.kind === "refused" && sent.status === 412
        ? "Accounts or setups changed. Try saving again."
        : sent,
    );
    if (sent.kind === "refused" && sent.status === 422) load.retry();
    if (sent.kind === "ok") props.onSaved(setupId ?? sent.setupId);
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
              <LoadProblem
                state={load.problem()}
                onRetry={load.refresh}
                loading="Loading scripts…"
                refused="Couldn't load scripts"
              />
            </div>
            <ColumnScroller class="step-list" tabindex={-1}>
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
            pool={pool()}
            picked={chosen()}
            onPick={choose}
            empty="Add accounts in Manager on your Mac."
          />
        </Scroller>
        <div class="dialog-foot">
          <div class="why" id="setup-why">
            <Show when={shownError()}>
              {(text) => (
                <p class="error" role="alert">
                  {text()}
                </p>
              )}
            </Show>
            <Show when={reason()}>{(text) => <p>{text()}</p>}</Show>
            <Blocked class="" />
          </div>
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
        </div>
        <Question
          open={review() !== null}
          onOpenChange={(open) => {
            if (!open) setReview(null);
          }}
          title="Replace the saved setup?"
          body={`${reviewing()?.changes ?? ""} Saving your draft will undo these changes.`}
        >
          <Answer variant="danger" onPress={() => save(reviewing()?.revision)}>
            Replace setup
          </Answer>
        </Question>
        <DialogClose class="btn icon dialog-close" data-variant="ghost" aria-label="Close">
          <Icon name="close" />
        </DialogClose>
      </DialogContent>
    </Dialog>
  );
}
