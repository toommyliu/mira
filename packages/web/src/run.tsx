import { matchesShortcut } from "@ui-sdk/core";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { Listbox, ListboxGroup, ListboxGroupLabel, ListboxItem } from "@ui-sdk/solid/listbox";
import { For, Show, createEffect, createMemo, createSignal, untrack } from "solid-js";

import { AccountPicker } from "./account-picker.tsx";
import {
  type AccountId,
  type Fetched,
  type PresetId,
  type RunEffect as AccountEffect,
  type ScriptId,
  type ScriptInputs,
  inputs,
} from "./api.ts";
import type { Order, RunInputs, Same, Values } from "./commands.ts";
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
import { returnFocus, scrollToFocused, scrollToRow } from "./focus.ts";
import { InputFields } from "./inputs.tsx";
import { folders, lookalikeSources, matchesScript, searchScripts } from "./library.ts";
import { Marquee } from "./marquee.tsx";
import { PresetMenu } from "./preset-menu.tsx";
import { NO_SOURCES, ScriptRows, scriptItems } from "./script-rows.tsx";
import { ColumnScroller, Scroller } from "./scroller.tsx";
import { SearchField } from "./search-field.tsx";
import {
  type Keys,
  eligible,
  firstPicks,
  keysOf,
  quickPicks,
  rowNote,
  type RunEffect,
  runEffect,
  runSummary,
} from "./targets.ts";
import { Act, Icon, LoadProblem, createLibrary, createLoad, problem, useRemote } from "./ui.tsx";
import { cleanValues, firstInvalid, initialValues, sameValues } from "./values.ts";

export type RunRequest =
  | { kind: "scope"; scope: Scope; picks: Keys | null }
  | { kind: "member"; key: MemberKey };

type Draft = { preset: PresetId | null; edits: Values };

type Failure = { action: "run" | "queue"; errors: ReadonlyMap<string, string> };

const RUN_KEYS = "mod+enter";
const ROW_PX = matchMedia("(pointer: coarse)").matches ? 44 : 30;
const SETTLE_MS = 120;

export function RunDialog(props: { request: RunRequest; onClose: () => void }) {
  const remote = useRemote();
  const load = createLibrary();
  const lib = createMemo(() => {
    const state = load.state();
    return state?.kind === "ok" ? state.value : null;
  });
  const finalFocus = returnFocus();
  const [query, setQuery] = createSignal("");
  const [chosen, setChosen] = createSignal<ScriptId | null>(null);
  const [settled, setSettled] = createSignal((): ScriptId | null => {
    chosen();
    return null;
  });
  createEffect(chosen, (id) => {
    const timer = setTimeout(() => setSettled(id), SETTLE_MS);
    return () => clearTimeout(timer);
  });
  const [draft, setDraft] = createSignal((): Draft => {
    chosen();
    return { preset: null, edits: {} };
  });
  const preset = createMemo(() => draft().preset);
  const edits = createMemo(() => draft().edits);
  const untouched = () => Object.keys(edits()).length === 0;
  const [failure, setFailure] = createSignal<Failure | null>((before) =>
    chosen() === null ? (before ?? null) : null,
  );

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
  const [picked, setPicked] = createSignal<Keys>(new Set());
  let seeded = false;
  createEffect(pool, (list) => {
    if (seeded || list.length === 0) return;
    seeded = true;
    const { request } = props;
    setPicked((request.kind === "scope" ? request.picks : null) ?? firstPicks(list, null));
  });
  const targets = createMemo((): readonly Member[] => {
    const one = single();
    if (props.request.kind === "member") return one === null ? [] : [one];
    const on = picked();
    return pool().filter((member) => on.has(keyText(member.key)));
  });
  const quick = createMemo(() => {
    const { request } = props;
    return quickPicks(
      pool(),
      remote.fleet(),
      request.kind === "scope" ? request.scope : { kind: "all" },
    );
  });

  const entries = createMemo(() => lib()?.entries ?? []);
  const entry = createMemo(() => entries().find((each) => each.id === chosen()) ?? null);
  const sources = createMemo(() => {
    const current = lib();
    return current === null ? NO_SOURCES : lookalikeSources(current);
  });
  const listed = (text: string) => folders(searchScripts(entries(), text));
  const sections = createMemo(() => listed(query()));
  const items = createMemo(() => scriptItems(sections()));
  const search = (text: string) => {
    setQuery(text);
    const current = entry();
    if (current !== null && matchesScript(current, text)) return;
    const left = listed(text).flatMap((section) => section.entries);
    if (!left.some(({ id }) => id === chosen())) setChosen((id) => left[0]?.id ?? id);
  };
  let scripts: HTMLElement | undefined;
  const listReady = createMemo(() => lib() !== null);
  createEffect(
    () => [chosen(), query(), listReady()],
    () => scrollToRow(scripts?.querySelector('[aria-selected="true"]')),
  );
  const step = (by: 1 | -1) => {
    const rows = sections().flatMap((section) => section.entries);
    const next = rows[rows.findIndex(({ id }) => id === chosen()) + by];
    if (next !== undefined) setChosen(next.id);
  };

  let autoPicked = false;
  createEffect(lib, (current) => {
    if (current === null) return;
    const currentChosen = untrack(chosen);
    if (currentChosen !== null) {
      autoPicked = true;
      if (!current.entries.some(({ id }) => id === currentChosen)) setChosen(null);
      else if (untrack(untouched)) search(untrack(query));
      return;
    }
    if (autoPicked) return;
    const left = listed(untrack(query)).flatMap((section) => section.entries);
    const recentScript = untrack(() => remote.fleet().recentScript);
    const recent = left.find(({ id }) => id === recentScript);
    const next = recent ?? left[0];
    if (next === undefined) return;
    autoPicked = true;
    setChosen(next.id);
  });
  const place = () => {
    const current = entry();
    if (current === null) return null;
    const source = sources().get(current.id);
    return [current.folder, source].filter((part) => part != null).join(" · ");
  };

  const asked = createMemo(
    () => {
      const current = entry();
      return current !== null && current.id === settled()
        ? {
            id: current.id,
            revision: current.presetsRevision ?? 0,
            presets: JSON.stringify(current.presets),
          }
        : null;
    },
    {
      equals: (a, b) => a?.id === b?.id && a?.revision === b?.revision && a?.presets === b?.presets,
    },
  );
  const details = createLoad(
    asked,
    async ({ id, revision }, signal) => {
      const result = await inputs(remote.token, id, signal);
      return result.kind === "ok" ? { ...result, value: { ...result.value, revision } } : result;
    },
    {
      keep: (previous, next) => previous.id === next.id,
    },
  );
  const form = createMemo(() => {
    const state = asked() === null ? null : details.state();
    return state?.kind === "ok" ? state.value : null;
  });
  const fields = createMemo(() => form()?.fields ?? [], {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const presets = createMemo(() => {
    const loaded = form();
    if (loaded === null) return entry()?.presets ?? [];
    return loaded.fields.length === 0 ? [] : loaded.presets;
  });
  const compiling = () =>
    entry()?.kind === "skua" && (asked() === null || details.state()?.kind === "loading");
  const missing = () => preset() !== null && !presets().some(({ id }) => id === preset());
  const lost = () => missing() && (untouched() || (form()?.fields.length ?? 0) === 0);
  const base = createMemo<ScriptInputs["presets"][number] | null>((before) => {
    const id = preset();
    const found = form()?.presets.find((each) => each.id === id);
    return found ?? (before?.id === id ? before : null) ?? null;
  });
  const stored = createMemo(() => base()?.values ?? form()?.current ?? {});
  const start = createMemo((): Values => {
    const loaded = form();
    return loaded === null ? {} : initialValues(loaded.fields, stored(), loaded.defaults);
  });
  const values = createMemo((): Values => ({ ...start(), ...edits() }));
  const edited = createMemo(() => {
    const loaded = form();
    return loaded !== null && !sameValues(loaded.fields, values(), start());
  });

  const snapshot = createMemo<{ script: ScriptId | null; preset: PresetId | null; values: Values }>(
    (before) => {
      const script = chosen();
      const id = preset();
      if (form() !== null) return { script, preset: id, values: values() };
      return before?.script === script && before.preset === id
        ? { ...before, values: { ...before.values, ...edits() } }
        : { script, preset: id, values: edits() };
    },
  );

  const choosePreset = (id: PresetId | null) =>
    setDraft({
      preset: id,
      edits: id === null && missing() && !untouched() ? snapshot().values : {},
    });

  const runInputs = (): RunInputs => {
    const loaded = form();
    const id = preset();
    if (loaded !== null) {
      const replaced = (base() ?? loaded).replaced;
      if (edited() || replaced?.length || missing())
        return { kind: "overrides", values: cleanValues(loaded.fields, values()) };
    }
    return id === null ? { kind: "current" } : { kind: "preset", id };
  };

  const reason = createMemo(() => {
    if (entry() === null) return "Choose a script";
    if (sections().length === 0) return "No scripts match";
    if (!sections().some((section) => section.entries.some(({ id }) => id === chosen())))
      return "Choose a script";
    if (targets().length === 0) return "Choose at least one account";
    if (lost()) return "Choose another preset";
    const loaded = form();
    if (loaded === null || (loaded.fields.length === 0 && !untouched()))
      return compiling() || !untouched() ? "Inputs haven't loaded" : null;
    return firstInvalid(loaded.fields, values());
  });
  const same = (): Same => (props.request.kind === "member" ? "restart" : "leave");
  const matching = createMemo(
    () =>
      targets().flatMap(({ account }) =>
        account?.runEffect === "stops" && account.script?.id === chosen()
          ? [{ id: account.id, tab: account.tabId, revision: account.revision }]
          : [],
      ),
    {
      equals: (a, b) =>
        a.length === b.length &&
        a.every(
          ({ id, tab, revision }, i) =>
            id === b[i]?.id && tab === b[i]?.tab && revision === b[i]?.revision,
        ),
    },
  );
  const comparison = createMemo(() => {
    const scriptId = chosen();
    const list = matching();
    if (list.length === 0 || scriptId === null || form() === null || reason() !== null) return null;
    const inputs = runInputs();
    return {
      type: "plan_run" as const,
      accounts: list.map(({ id }) => id),
      scriptId,
      same: same(),
      values: inputs.kind === "overrides" ? inputs.values : stored(),
    };
  });
  const plan = createLoad(
    comparison,
    async (order): Promise<Fetched<Map<AccountId, AccountEffect>>> => {
      const sent = await untrack(() => remote.send(order));
      if (sent.kind === "offline") return { kind: "unreachable" };
      if (sent.kind !== "ok") return sent;
      const effects = sent.effects;
      if (effects?.length !== order.accounts.length)
        return { kind: "refused", error: "Couldn't check the running scripts." };
      const result = new Map<AccountId, AccountEffect>();
      order.accounts.forEach((id, i) => {
        const effect = effects[i];
        if (effect !== undefined) result.set(id, effect);
      });
      return { kind: "ok", value: result };
    },
  );
  const checking = () =>
    matching().length > 0 && (comparison() === null || plan.state()?.kind !== "ok");
  const effectOf = (member: Member): RunEffect => {
    const state = plan.state();
    if (member.account !== null && comparison() !== null && state?.kind === "ok") {
      return state.value.get(member.account.id) ?? member.account.runEffect;
    }
    return runEffect(member);
  };
  const allStay = () => targets().every((member) => effectOf(member) === "stays");
  const having = (effect: RunEffect) => targets().filter((member) => runEffect(member) === effect);
  const stuck = () => having("queues");
  const canQueue = () =>
    (having("stops").length > 0 || having("clears").length > 0 || stuck().length > 0) &&
    targets().every((member) => can(member.row, "enqueue"));

  let sending = false;
  const dispatch = async (
    action: Failure["action"],
    build: (member: Member, scriptId: ScriptId, inputs: RunInputs) => Order | null,
  ) => {
    const current = entry();
    if (current === null || sending) return;
    sending = true;
    const chosenInputs = runInputs();
    const unable: Member[] = [];
    const skipped: Member[] = [];
    const jobs = targets().flatMap((member) => {
      if (action === "run" && effectOf(member) === "stays") {
        skipped.push(member);
        return [];
      }
      const order = build(member, current.id, chosenInputs);
      if (order !== null) return [{ member, order }];
      unable.push(member);
      return [];
    });
    const answered = await remote.sendAll(jobs).finally(() => {
      sending = false;
    });
    const failed = [
      ...unable.map((member) => ({ member, error: "This account can't run scripts right now" })),
      ...answered.flatMap(({ member, sent }) => {
        const error = problem(sent);
        return error === null ? [] : [{ member, error }];
      }),
    ];
    if (failed.length === 0) {
      props.onClose();
      return;
    }
    const retry = failed.map(({ member }) => member);
    // A stale preview can also change which accounts already match.
    if (answered.some(({ sent }) => sent.kind === "refused" && sent.status === 412))
      retry.push(...skipped);
    setPicked(keysOf(retry));
    setFailure({
      action,
      errors: new Map(failed.map(({ member, error }) => [keyText(member.key), error])),
    });
    if (answered.some(({ sent }) => sent.kind === "refused" && sent.status === 422)) load.retry();
  };
  const run = () =>
    dispatch("run", (member, scriptId, inputs) => {
      const account = member.account;
      if (account === null) return runOrder(member, remote.fleet(), scriptId, inputs);
      const effect = effectOf(member);
      if (effect === "queues") return null;
      const { id, tabId, revision, launchJob } = account;
      return {
        type: "run_account",
        scriptId,
        inputs,
        target: {
          accountId: id,
          accountsRevision: remote.fleet().accountsRevision,
          inputsRevision: form()?.revision ?? entry()?.presetsRevision ?? 0,
          tabId,
          revision,
          launchJob,
          same: same(),
          effect,
        },
      };
    });
  const enqueue = () =>
    dispatch("queue", (member, scriptId, chosenInputs) => {
      const to = target(member, remote.fleet());
      return to === null ? null : { type: "enqueue", target: to, scriptId, inputs: chosenInputs };
    });

  const title = () => {
    const one = single();
    return one === null ? "Run script" : `Run script on ${one.name}`;
  };
  const primary = () => {
    const n = targets().length;
    return props.request.kind === "member" || n === 0
      ? "Run script"
      : `Run on ${count(n, "account", "accounts")}`;
  };
  const failed = createMemo(() => {
    const current = failure();
    if (current === null) return null;
    const errors = targets().flatMap(({ key }) => current.errors.get(keyText(key)) ?? []);
    if (errors.length === 0) return null;
    return props.request.kind === "member"
      ? errors.join(" ")
      : `Couldn't ${current.action} on ${count(errors.length, "account", "accounts")}. See why in the list.`;
  });
  let runButton: HTMLElement | undefined;
  const bindRunKeys = (content: HTMLElement) =>
    content.addEventListener(
      "keydown",
      (event) => {
        if (!matchesShortcut(event, RUN_KEYS)) return;
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) runButton?.click();
      },
      { capture: true },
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
      <DialogContent
        ref={bindRunKeys}
        class={`dialog run-dialog ${props.request.kind === "member" ? "single" : ""}`}
        initialFocus={matchMedia("(pointer: coarse)").matches ? "content" : "auto"}
        finalFocus={finalFocus}
      >
        <div class="dialog-head">
          <DialogTitle class="dialog-title">{title()}</DialogTitle>
        </div>
        <Scroller class="columns">
          <div class="library" onFocusIn={scrollToFocused}>
            <SearchField
              label="Search scripts"
              value={query()}
              onChange={search}
              onKeyDown={(event) => {
                if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                event.preventDefault();
                step(event.key === "ArrowDown" ? 1 : -1);
              }}
            />
            <Scroller class="library-list">
              <LoadProblem
                state={load.problem()}
                onRetry={load.refresh}
                loading="Loading scripts…"
              />
              <Show when={sections().length > 0}>
                <Listbox
                  aria-label="Script library"
                  ref={(element: HTMLElement) => {
                    scripts = element;
                  }}
                  items={items()}
                  value={chosen()}
                  onValueChange={(next) => {
                    if (next !== null) setChosen(next);
                  }}
                >
                  <ScriptRows
                    sections={sections()}
                    sources={sources()}
                    rowPx={ROW_PX}
                    kept={chosen()}
                    Group={ListboxGroup}
                    GroupLabel={ListboxGroupLabel}
                  >
                    {(row, name) => (
                      <ListboxItem
                        class="script"
                        value={row().entry.id}
                        label={row().entry.name}
                        index={row().index}
                        style={row().style}
                      >
                        {name}
                      </ListboxItem>
                    )}
                  </ScriptRows>
                </Listbox>
              </Show>
              <div role="status">
                <Show when={lib() !== null && sections().length === 0}>
                  <p class="empty">No scripts match.</p>
                </Show>
              </div>
            </Scroller>
          </div>
          <div class="detail">
            <Show when={entry()} fallback={<p class="empty">Choose a script.</p>}>
              {(current) => (
                <>
                  <div class="detail-head">
                    <div class="detail-title">
                      <h3>{current().name}</h3>
                      <Show when={presets().length > 0 || missing()}>
                        <PresetMenu
                          presets={presets()}
                          value={preset()}
                          edited={edited()}
                          onChange={choosePreset}
                        />
                      </Show>
                    </div>
                    <Show when={place()} keyed>
                      {(text) => (
                        <p class="muted">
                          <Marquee>
                            <code>{text}</code>
                          </Marquee>
                        </p>
                      )}
                    </Show>
                  </div>
                  <ColumnScroller class="detail-body">
                    <Show when={current().description}>{(text) => <p>{text()}</p>}</Show>
                    <Show when={current().tags.length > 0}>
                      <div class="tags">
                        <For each={current().tags}>{(tag) => <span class="tag">{tag}</span>}</For>
                      </div>
                    </Show>
                    <LoadProblem
                      state={details.problem()}
                      onRetry={details.refresh}
                      loading="Loading inputs…"
                    />
                    <Show when={lost() ? null : form()}>
                      {(loaded) => (
                        <Show
                          when={loaded().fields.length > 0}
                          fallback={
                            <p class="note">
                              {loaded().unread
                                ? "Mira couldn't read this script's inputs, so it runs with its saved ones."
                                : "This script has no inputs."}
                            </p>
                          }
                        >
                          <div class="detail-inputs">
                            <InputFields
                              fields={fields()}
                              values={values()}
                              onChange={(key, value) =>
                                setDraft((all) => ({
                                  ...all,
                                  edits: { ...all.edits, [key]: value },
                                }))
                              }
                            />
                          </div>
                        </Show>
                      )}
                    </Show>
                  </ColumnScroller>
                </>
              )}
            </Show>
          </div>
          <Show when={props.request.kind === "scope"}>
            <AccountPicker
              pool={pool()}
              picked={keysOf(targets())}
              onPick={setPicked}
              empty="No accounts here can run scripts."
              quick={quick()}
              errors={failure()?.errors}
              note={(member, picked) => rowNote(member, picked, effectOf(member))}
            />
          </Show>
        </Scroller>
        <div class="dialog-foot">
          <div class="why" id="run-why">
            <p>
              <Show when={failed()}>
                {(text) => (
                  <span class="failures" role="alert">
                    {text()}{" "}
                  </span>
                )}
              </Show>
              {reason() ?? (checking() ? null : runSummary(targets(), effectOf))}
            </p>
            <LoadProblem
              state={plan.problem()}
              onRetry={plan.refresh}
              loading="Checking running scripts…"
            />
          </div>
          <Show when={canQueue()}>
            <Act
              onPress={enqueue}
              describedBy="run-why"
              disabled={reason() !== null}
              reason={remote.blocked()}
            >
              Add to queue
            </Act>
          </Show>
          <Act
            variant="primary"
            shortcut={RUN_KEYS}
            ref={(element) => {
              runButton = element;
            }}
            onPress={run}
            describedBy="run-why"
            disabled={reason() !== null || checking() || allStay()}
            reason={
              remote.blocked() ??
              (reason() === null && stuck().length > 0
                ? `${stuck().length === 1 ? names(stuck().map(({ name }) => name)) : count(stuck().length, "account", "accounts")} can only queue scripts right now`
                : null)
            }
          >
            {primary()}
          </Act>
        </div>
        <DialogClose class="btn icon dialog-close" data-variant="ghost" aria-label="Close">
          <Icon name="close" />
        </DialogClose>
      </DialogContent>
    </Dialog>
  );
}
