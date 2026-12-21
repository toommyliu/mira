import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";

import { type Entry, type ScriptId, inputs, library } from "./api.ts";
import type { Order, RunInputs, Values } from "./commands.ts";
import { count, names } from "./facts.ts";
import {
  type Member,
  type MemberKey,
  type Scope,
  can,
  find,
  inScope,
  keyText,
  runOrder,
  target,
} from "./fleet.ts";
import { InputFields } from "./inputs.tsx";
import { folders, matches, sourceName } from "./library.ts";
import { Act, Icon, LoadProblem, StatusWord, createLoad, flag, problem, useRemote } from "./ui.tsx";
import { cleanValues, firstInvalid, initialValues } from "./values.ts";

export type RunRequest = { kind: "scope"; scope: Scope } | { kind: "member"; key: MemberKey };

type SourcePick = { kind: "all" } | { kind: "source"; id: number | null };
type InputsPick =
  | { kind: "current" }
  | { kind: "preset"; id: string }
  | { kind: "custom" }
  | { kind: "missing" };

const idle = (member: Member) => can(member.row, "run") && member.row.login === "online";
const online = (member: Member) => member.row.login === "online";

const eligible = (member: Member) =>
  can(member.row, "run") || can(member.row, "replace") || can(member.row, "enqueue");

export function RunDialog(props: { request: RunRequest; onClose: () => void }) {
  const remote = useRemote();
  const load = createLoad(
    () => true,
    () => library(remote.token),
  );
  const lib = () => {
    const state = load.state();
    return state?.kind === "ok" ? state.value : null;
  };
  const [query, setQuery] = createSignal("");
  const [source, setSource] = createSignal<SourcePick>({ kind: "all" });
  const [chosen, setChosen] = createSignal<ScriptId | null>(null);
  const [pick, setPick] = createSignal<InputsPick>({ kind: "current" });
  const [values, setValues] = createSignal<Values>({});
  const [failures, setFailures] = createSignal<readonly { name: string; error: string }[]>([]);

  const single = createMemo(() => {
    const request = props.request;
    return request.kind === "member" ? find(remote.members(), request.key) : null;
  });
  const pool = createMemo(() => {
    const request = props.request;
    return request.kind === "scope"
      ? inScope(remote.members(), remote.fleet(), request.scope).filter(eligible)
      : [];
  });
  const [picked, setPicked] = createSignal<ReadonlySet<string>>(new Set());
  let seeded = false;
  createEffect(pool, (list) => {
    if (seeded || list.length === 0) return;
    seeded = true;
    setPicked(new Set(list.filter(idle).map((member) => keyText(member.key))));
  });
  const targets = createMemo((): readonly Member[] => {
    const one = single();
    if (props.request.kind === "member") return one === null ? [] : [one];
    const on = picked();
    return pool().filter((member) => on.has(keyText(member.key)));
  });

  const entries = createMemo(() => lib()?.entries ?? []);
  const searched = createMemo(() => entries().filter((entry) => matches(entry, query())));
  const shown = createMemo(() => {
    const current = source();
    return current.kind === "all"
      ? searched()
      : searched().filter((entry) => entry.source === current.id);
  });
  const recents = createMemo(() => {
    const current = lib();
    if (current === null || query() !== "" || source().kind !== "all") return [];
    return current.recents.flatMap((id) => current.entries.find((entry) => entry.id === id) ?? []);
  });
  const sourcePills = createMemo(() => {
    const current = lib();
    if (current === null) return [];
    const ids = [...new Set(current.entries.map((entry) => entry.source))];
    return ids.map((id) => ({
      id,
      name: sourceName(current, id),
      count: searched().filter((entry) => entry.source === id).length,
    }));
  });

  let autoPicked = false;
  createEffect(lib, (current) => {
    if (current === null) return;
    const currentChosen = chosen();
    if (currentChosen !== null) {
      const matched = current.entries.find((each) => each.id === currentChosen);
      if (matched === undefined) {
        setChosen(null);
      } else {
        const currentPick = pick();
        if (
          currentPick.kind === "preset" &&
          !matched.presets.some((each) => each.id === currentPick.id)
        ) {
          setPick({ kind: "missing" });
        }
      }
      return;
    }
    if (autoPicked) return;
    autoPicked = true;
    setChosen(current.recents[0] ?? current.entries[0]?.id ?? null);
  });
  const entry = createMemo(() => entries().find((each) => each.id === chosen()) ?? null);
  createEffect(chosen, (id) => {
    setPick({ kind: "current" });
    if (id !== null) setFailures([]);
  });

  const custom = createLoad(
    () => (pick().kind === "custom" ? chosen() : null),
    (id) => inputs(remote.token, id),
  );
  const fields = createMemo(() => {
    const state = custom.state();
    return state?.kind === "ok" && state.value.kind === "typescript" ? state.value : null;
  });
  createEffect(fields, (current) => {
    if (current !== null)
      setValues(initialValues(current.fields, current.current, current.defaults));
  });

  const runInputs = (): RunInputs | null => {
    const current = pick();
    switch (current.kind) {
      case "current":
        return { kind: "current" };
      case "preset": {
        const preset = entry()?.presets.find((each) => each.id === current.id);
        return preset === undefined ? null : { kind: "preset", id: preset.id };
      }
      case "custom": {
        const loaded = fields();
        return loaded === null
          ? null
          : { kind: "overrides", values: cleanValues(loaded.fields, values()) };
      }
      case "missing":
        return null;
    }
  };

  const reason = () => {
    const current = entry();
    if (current === null) return "Choose a script";
    if (targets().length === 0) return "Choose at least one account";
    const currentPick = pick();
    if (
      currentPick.kind === "missing" ||
      (currentPick.kind === "preset" && !current.presets.some((each) => each.id === currentPick.id))
    ) {
      return "Choose inputs";
    }
    if (currentPick.kind === "custom") {
      const loaded = fields();
      if (loaded === null) return "Loading inputs";
      return firstInvalid(loaded.fields, values());
    }
    return null;
  };
  const replacing = () =>
    targets().filter((member) => !can(member.row, "run") && can(member.row, "replace"));
  const stuck = () =>
    targets().filter((member) => !can(member.row, "run") && !can(member.row, "replace"));
  const notOpen = () => targets().filter((member) => member.row.tabId === null);
  const why = () =>
    [
      replacing().length > 0
        ? `Stops the script running on ${names(replacing().map((member) => member.name))}.`
        : null,
      notOpen().length > 0
        ? `${names(notOpen().map((member) => member.name))} ${notOpen().length === 1 ? "opens" : "open"} first.`
        : null,
    ]
      .filter((part) => part !== null)
      .join(" ");
  const canQueue = () =>
    targets().length > 0 && targets().every((member) => can(member.row, "enqueue"));
  const allBusy = () =>
    targets().length > 0 && targets().every((member) => !can(member.row, "run"));

  const dispatch = async (
    build: (member: Member, scriptId: ScriptId, inputs: RunInputs) => Order | null,
  ) => {
    const current = entry();
    const chosenInputs = runInputs();
    if (current === null || chosenInputs === null) return;
    const results = await Promise.all(
      targets().map(async (member) => {
        const order = build(member, current.id, chosenInputs);
        if (order === null)
          return { member, error: "This account can't run scripts right now", reload: false };
        const sent = await remote.send(order);
        if (sent.kind === "signedOut") return { member, error: null, reload: false };
        return {
          member,
          error: problem(sent),
          reload: sent.kind === "refused" && sent.status === 422,
        };
      }),
    );
    const failed = results.flatMap(({ member, error, reload }) =>
      error === null ? [] : [{ member, error, reload }],
    );
    if (failed.length === 0) {
      props.onClose();
      return;
    }
    setPicked(new Set(failed.map(({ member }) => keyText(member.key))));
    setFailures(failed.map(({ member, error }) => ({ name: member.name, error })));
    if (failed.some(({ reload }) => reload)) load.retry();
  };
  const run = () =>
    dispatch((member, scriptId, chosenInputs) =>
      runOrder(member, remote.fleet(), scriptId, chosenInputs),
    );
  const enqueue = () =>
    dispatch((member, scriptId, chosenInputs) => {
      const to = target(member, remote.fleet());
      return to === null ? null : { type: "enqueue", target: to, scriptId, inputs: chosenInputs };
    });

  const title = () => {
    const one = single();
    return one === null ? "Run a script" : `Run on ${one.name}`;
  };
  const primary = () => {
    const one = single();
    if (one !== null) return can(one.row, "run") ? "Run" : "Replace script";
    return `Run on ${count(targets().length, "account", "accounts")}`;
  };
  const toggle = (member: Member, on: boolean) =>
    setPicked((current) => {
      const next = new Set(current);
      if (on) next.add(keyText(member.key));
      else next.delete(keyText(member.key));
      return next;
    });
  const select = (rule: (member: Member) => boolean) =>
    setPicked(
      new Set(
        pool()
          .filter(rule)
          .map((member) => keyText(member.key)),
      ),
    );

  return (
    <Dialog
      open
      presentation="auto"
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <DialogBackdrop class="backdrop" />
      <DialogContent class="dialog wide run-dialog">
        <div class="dialog-head">
          <DialogTitle class="dialog-title">{title()}</DialogTitle>
          <DialogClose class="btn icon" data-variant="ghost" aria-label="Close">
            <Icon name="close" />
          </DialogClose>
        </div>
        <div class="run-body">
          <div class="library">
            <label class="search">
              <Icon name="search" />
              <input
                class="search-input"
                type="search"
                aria-label="Search scripts"
                value={query()}
                onInput={(event) => setQuery(event.currentTarget.value)}
              />
            </label>
            <Show when={sourcePills().length > 1}>
              <div class="pills" role="group" aria-label="Source">
                <Button
                  class="pill"
                  aria-pressed={flag(source().kind === "all")}
                  onClick={() => setSource({ kind: "all" })}
                >
                  All<span class="pill-count tnum">{searched().length}</span>
                </Button>
                <For each={sourcePills()}>
                  {(pill) => (
                    <Button
                      class="pill"
                      aria-pressed={flag(
                        (() => {
                          const current = source();
                          return current.kind === "source" && current.id === pill.id;
                        })(),
                      )}
                      onClick={() => setSource({ kind: "source", id: pill.id })}
                    >
                      {pill.name}
                      <span class="pill-count tnum">{pill.count}</span>
                    </Button>
                  )}
                </For>
              </div>
            </Show>
            <div class="library-list">
              <LoadProblem state={load.state()} onRetry={load.retry} loading="Loading scripts…" />
              <Show when={recents().length > 0}>
                <h3 class="folder">Recent</h3>
                <For each={recents()}>
                  {(each) => (
                    <ScriptButton entry={each} chosen={chosen() === each.id} onChoose={setChosen} />
                  )}
                </For>
              </Show>
              <For each={folders(shown())}>
                {(group) => (
                  <>
                    <Show when={group.folder}>
                      {(folder) => (
                        <h3 class="folder">
                          <Icon name="folder" />
                          {folder()}
                        </h3>
                      )}
                    </Show>
                    <For each={group.entries}>
                      {(each) => (
                        <ScriptButton
                          entry={each}
                          chosen={chosen() === each.id}
                          onChoose={setChosen}
                        />
                      )}
                    </For>
                  </>
                )}
              </For>
              <Show when={lib() !== null && shown().length === 0}>
                <p class="empty">No scripts match.</p>
              </Show>
            </div>
          </div>
          <div class="detail">
            <Show when={entry()} fallback={<p class="empty">Choose a script.</p>}>
              {(current) => (
                <>
                  <div class="detail-head">
                    <strong>{current().name}</strong>
                    <Show when={current().folder}>
                      {(folder) => <code class="muted">{folder()}</code>}
                    </Show>
                  </div>
                  <Show when={current().description}>{(text) => <p>{text()}</p>}</Show>
                  <Show when={current().tags.length > 0}>
                    <div class="tags">
                      <For each={current().tags}>{(tag) => <span class="tag">{tag}</span>}</For>
                    </div>
                  </Show>
                  <label class="field">
                    <span class="field-label">Inputs</span>
                    <select
                      class="input"
                      value={(() => {
                        const current = pick();
                        return current.kind === "preset" ? `preset:${current.id}` : current.kind;
                      })()}
                      onChange={(event) => {
                        const raw = event.currentTarget.value;
                        if (raw === "missing") return;
                        setPick(
                          raw === "custom"
                            ? { kind: "custom" }
                            : raw.startsWith("preset:")
                              ? { kind: "preset", id: raw.slice("preset:".length) }
                              : { kind: "current" },
                        );
                      }}
                    >
                      <Show when={pick().kind === "missing"}>
                        <option value="missing" disabled hidden>
                          Choose inputs…
                        </option>
                      </Show>
                      <option value="current">Saved inputs</option>
                      <For each={current().presets}>
                        {(preset) => <option value={`preset:${preset.id}`}>{preset.name}</option>}
                      </For>
                      <Show when={current().kind === "typescript"}>
                        <option value="custom">Custom for this run</option>
                      </Show>
                    </select>
                  </label>
                  <Show when={pick().kind === "custom"}>
                    <LoadProblem
                      state={custom.state()}
                      onRetry={custom.retry}
                      loading="Loading inputs…"
                    />
                    <Show when={fields()}>
                      {(loaded) => (
                        <Show
                          when={loaded().fields.length > 0}
                          fallback={<p class="muted">This script has no inputs.</p>}
                        >
                          <InputFields
                            fields={loaded().fields}
                            values={values()}
                            onChange={(key, value) =>
                              setValues((all) => ({ ...all, [key]: value }))
                            }
                          />
                          <p class="note">These values apply to this run only.</p>
                        </Show>
                      )}
                    </Show>
                  </Show>
                </>
              )}
            </Show>
            <Show when={props.request.kind === "scope"}>
              <div class="targets">
                <div class="targets-head">
                  <span class="field-label">Accounts</span>
                  <span class="grow" />
                  <Button class="btn" data-variant="ghost" onClick={() => select(idle)}>
                    Select idle
                  </Button>
                  <Button class="btn" data-variant="ghost" onClick={() => select(online)}>
                    Select online
                  </Button>
                  <Button class="btn" data-variant="ghost" onClick={() => select(() => true)}>
                    Select all
                  </Button>
                </div>
                <Show
                  when={pool().length > 0}
                  fallback={<p class="empty">No accounts here can run scripts.</p>}
                >
                  <ul class="target-list">
                    <For each={pool()} keyed={(member: Member) => keyText(member.key)}>
                      {(member) => (
                        <li>
                          <label class="target">
                            <Checkbox
                              class="checkbox"
                              checked={picked().has(keyText(member().key))}
                              onCheckedChange={(checked) => toggle(member(), checked === true)}
                            >
                              <CheckboxIndicator class="checkbox-mark">
                                <Icon name="check" />
                              </CheckboxIndicator>
                            </Checkbox>
                            <span class="target-name">{member().name}</span>
                            <StatusWord row={member().row} />
                            <span class="muted target-script">
                              {member().row.script?.name ?? ""}
                            </span>
                          </label>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </div>
            </Show>
          </div>
        </div>
        <div class="dialog-foot">
          <Show
            when={failures().length > 0}
            fallback={<span class="why">{reason() ?? why()}</span>}
          >
            <ul class="failures" role="alert">
              <For each={failures()}>
                {(failure) => (
                  <li>
                    <strong>{failure.name}:</strong> {failure.error}
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <Show when={(allBusy() || stuck().length > 0) && canQueue()}>
            <Act onPress={enqueue} reason={reason()}>
              Add to queue
            </Act>
          </Show>
          <Act
            variant="primary"
            onPress={run}
            reason={
              reason() ??
              (stuck().length > 0
                ? `${names(stuck().map((member) => member.name))} can only queue scripts right now`
                : null)
            }
          >
            {primary()}
          </Act>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function ScriptButton(props: { entry: Entry; chosen: boolean; onChoose: (id: ScriptId) => void }) {
  return (
    <Button
      class="script"
      aria-pressed={flag(props.chosen)}
      onClick={() => props.onChoose(props.entry.id)}
    >
      <span class="script-name">
        {props.entry.name}
        <Show when={props.entry.kind === "skua"}>
          <span class="tag">Skua</span>
        </Show>
      </span>
      <Show when={props.entry.description}>
        {(text) => <span class="script-note muted">{text()}</span>}
      </Show>
    </Button>
  );
}
