import { matchesShortcut } from "@ui-sdk/core";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { Listbox, ListboxGroup, ListboxGroupLabel, ListboxItem } from "@ui-sdk/solid/listbox";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";

import { AccountPicker } from "./account-picker.tsx";
import { type Entry, type PresetId, type ScriptId, inputs, library } from "./api.ts";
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
import { returnFocus, scrollToFocused, scrollToRow } from "./focus.ts";
import { InputFields } from "./inputs.tsx";
import { folders, lookalikeSources, searchScripts } from "./library.ts";
import { Marquee } from "./marquee.tsx";
import { PresetMenu } from "./preset-menu.tsx";
import { ColumnScroller, Scroller } from "./scroller.tsx";
import { SearchField } from "./search-field.tsx";
import {
  type Keys,
  eligible,
  keysOf,
  quickPicks,
  ready,
  rowNote,
  type RunEffect,
  runEffect,
  runSummary,
} from "./targets.ts";
import { Act, Icon, LoadProblem, createLoad, problem, useRemote } from "./ui.tsx";
import { cleanValues, firstInvalid, initialValues, sameValues } from "./values.ts";

export type RunRequest = { kind: "scope"; scope: Scope } | { kind: "member"; key: MemberKey };

type Failure = { action: "run" | "queue"; errors: ReadonlyMap<string, string> };

const RUN_KEYS = "mod+enter";
const SETTLE_MS = 120;
const NO_SOURCES: ReturnType<typeof lookalikeSources> = new Map();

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
  const [preset, setPreset] = createSignal((): PresetId | null => {
    chosen();
    return null;
  });
  const [edits, setEdits] = createSignal((): Values => {
    chosen();
    preset();
    return {};
  });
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
    setPicked(keysOf(list.filter(ready)));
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
  const sources = createMemo(() => {
    const current = lib();
    return current === null ? NO_SOURCES : lookalikeSources(current);
  });
  const listed = (text: string) => folders(searchScripts(entries(), text));
  const sections = createMemo(() => listed(query()));
  const search = (text: string) => {
    setQuery(text);
    const left = listed(text).flatMap((section) => section.entries);
    if (!left.some(({ id }) => id === chosen())) setChosen((id) => left[0]?.id ?? id);
  };
  let scripts: HTMLElement | undefined;
  createEffect(
    () => [chosen(), sections()],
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
    const currentChosen = chosen();
    if (currentChosen !== null) {
      if (current.entries.some(({ id }) => id === currentChosen)) search(query());
      else setChosen(null);
      return;
    }
    if (autoPicked) return;
    autoPicked = true;
    const left = listed(query()).flatMap((section) => section.entries);
    const recent = left.find(({ id }) => id === current.recents[0]);
    setChosen((recent ?? left[0])?.id ?? null);
  });
  const entry = createMemo(() => entries().find((each) => each.id === chosen()) ?? null);
  const place = () => {
    const current = entry();
    if (current === null) return null;
    const source = sources().get(current.id);
    return [current.folder, source].filter((part) => part != null).join(" · ");
  };

  const asked = createMemo(() => {
    const current = entry();
    return current !== null && current.id === settled() ? current.id : null;
  });
  const details = createLoad(asked, (id, signal) => inputs(remote.token, id, signal));
  const form = createMemo(() => {
    const state = asked() === null ? null : details.state();
    return state?.kind === "ok" ? state.value : null;
  });
  const presets = createMemo(() => {
    const loaded = form();
    if (loaded === null) return entry()?.presets ?? [];
    return loaded.fields.length === 0 ? [] : loaded.presets;
  });
  const compiling = () =>
    entry()?.kind === "skua" && (asked() === null || details.state()?.kind === "loading");
  const missing = () => preset() !== null && !presets().some(({ id }) => id === preset());
  const stored = createMemo(() => {
    const loaded = form();
    return loaded?.presets.find(({ id }) => id === preset())?.values ?? loaded?.current ?? {};
  });
  const start = createMemo((): Values => {
    const loaded = form();
    return loaded === null ? {} : initialValues(loaded.fields, stored(), loaded.defaults);
  });
  const values = createMemo((): Values => ({ ...start(), ...edits() }));
  const edited = createMemo(() => {
    const loaded = form();
    return loaded !== null && !sameValues(loaded.fields, values(), start());
  });

  const runInputs = (): RunInputs => {
    const loaded = form();
    const id = preset();
    if (loaded !== null) {
      const kept = { ...start(), ...stored() };
      const replaced = loaded.fields.some(
        ({ key }) => JSON.stringify(start()[key]) !== JSON.stringify(kept[key]),
      );
      if (edited() || replaced)
        return { kind: "overrides", values: cleanValues(loaded.fields, values()) };
    }
    return id === null ? { kind: "current" } : { kind: "preset", id };
  };

  const reason = () => {
    if (entry() === null) return "Choose a script";
    if (sections().length === 0) return "No scripts match";
    if (targets().length === 0) return "Choose at least one account";
    if (missing()) return "Choose another preset";
    const loaded = form();
    if (loaded === null)
      return compiling() || Object.keys(edits()).length > 0 ? "Inputs haven't loaded" : null;
    return firstInvalid(loaded.fields, values());
  };
  const having = (effect: RunEffect) => targets().filter((member) => runEffect(member) === effect);
  const stuck = () => having("queues");
  const canQueue = () =>
    (having("stops").length > 0 || stuck().length > 0) &&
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
    ).finally(() => {
      sending = false;
    });
    const failed = results.flatMap(({ member, error, reload }) =>
      error === null ? [] : [{ member, error, reload }],
    );
    if (failed.length === 0) {
      props.onClose();
      return;
    }
    setPicked(keysOf(failed.map(({ member }) => member)));
    setFailure({
      action,
      errors: new Map(failed.map(({ member, error }) => [keyText(member.key), error])),
    });
    if (failed.some(({ reload }) => reload)) load.retry();
  };
  const run = () =>
    dispatch("run", (member, scriptId, chosenInputs) =>
      runOrder(member, remote.fleet(), scriptId, chosenInputs),
    );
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
              <LoadProblem state={load.state()} onRetry={load.retry} loading="Loading scripts…" />
              <Show when={sections().length > 0}>
                <Listbox
                  aria-label="Script library"
                  ref={(element: HTMLElement) => {
                    scripts = element;
                  }}
                  value={chosen()}
                  onValueChange={(next) => {
                    if (next !== null) setChosen(next);
                  }}
                >
                  <For each={sections()}>
                    {(section) => (
                      <Show
                        when={section.folder}
                        fallback={<Scripts entries={section.entries} sources={sources()} />}
                      >
                        {(folder) => (
                          <ListboxGroup>
                            <ListboxGroupLabel class="folder">
                              <Marquee>{folder()}</Marquee>
                            </ListboxGroupLabel>
                            <Scripts entries={section.entries} sources={sources()} />
                          </ListboxGroup>
                        )}
                      </Show>
                    )}
                  </For>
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
                          onChange={setPreset}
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
                      state={details.state()}
                      onRetry={details.retry}
                      loading="Loading inputs…"
                    />
                    <Show when={missing() ? null : form()}>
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
                              fields={loaded().fields}
                              values={values()}
                              onChange={(key, value) =>
                                setEdits((all) => ({ ...all, [key]: value }))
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
              note={rowNote}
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
              {reason() ?? runSummary(targets())}
            </p>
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
            disabled={reason() !== null}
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

function Scripts(props: {
  entries: readonly Entry[];
  sources: ReturnType<typeof lookalikeSources>;
}) {
  return (
    <For each={props.entries}>
      {(entry) => (
        <ListboxItem class="script" value={entry.id} label={entry.name}>
          <span class="script-name">{entry.name}</span>
          <Show when={props.sources.get(entry.id)}>
            {(source) => <span class="muted script-source">{source()}</span>}
          </Show>
        </ListboxItem>
      )}
    </For>
  );
}
