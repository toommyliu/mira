import { Button } from "@ui-sdk/solid/button";
import { Listbox, ListboxItem } from "@ui-sdk/solid/listbox";
import type { JSX } from "@solidjs/web";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import {
  type Accessor,
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  flush,
  lazy,
  Loading,
  onCleanup,
} from "solid-js";

import {
  type Line,
  type LogEvent,
  type Row,
  type Session,
  type Setup,
  type Snapshot,
  pair,
  savedSession,
} from "./api.ts";
import { character, clock, login, place, progress, queue, script, tone } from "./format.ts";
import { follow } from "./stream.ts";

const Controls = lazy(() => import("./controls.tsx"), { export: "Controls" });
const SetupControls = lazy(() => import("./controls.tsx"), { export: "SetupControls" });

const KEEP_LINES = 500;

type Item = { kind: "line"; line: Line } | { kind: "gap"; key: string };

function takeGrant(): string | null {
  if (location.pathname !== "/pair") return null;
  const grant = location.hash.slice(1);
  history.replaceState(null, "", "/");
  return grant === "" ? null : grant;
}

export function App() {
  const [session, setSession] = createSignal(savedSession());
  const [grant, setGrant] = createSignal(takeGrant());
  const [notice, setNotice] = createSignal<string | null>(null);
  const adopt = () => {
    const saved = savedSession();
    if (saved === null || saved.token === session()?.token) return false;
    setSession(saved);
    setNotice(null);
    return true;
  };
  const signedOut = (token: string) => {
    if (token !== session()?.token || adopt()) return;
    setSession(null);
    setNotice("This browser was signed out.");
  };
  const stored = () => void adopt();
  window.addEventListener("storage", stored);
  onCleanup(() => window.removeEventListener("storage", stored));
  return (
    <Switch>
      <Match when={grant()}>
        {(grant) => (
          <Pair
            grant={grant()}
            onPaired={(paired) => {
              setGrant(null);
              setSession(paired);
            }}
            onRefused={(why) => {
              setGrant(null);
              setNotice(why);
            }}
          />
        )}
      </Match>
      <Match when={session()}>
        {(current) => <Dashboard session={current()} onSignedOut={signedOut} />}
      </Match>
      <Match when={true}>
        <Unpaired notice={notice()} />
      </Match>
    </Switch>
  );
}

const HOW_TO_PAIR =
  "In Mira, open Settings → Remote access, press Pair… and open the link it shows.";

function Unpaired(props: { notice: string | null }) {
  return (
    <main class="welcome">
      <h1>This browser isn't paired</h1>
      <Show when={props.notice}>{(notice) => <p class="notice">{notice()}</p>}</Show>
      <p>{HOW_TO_PAIR}</p>
    </main>
  );
}

function Pair(props: {
  grant: string;
  onPaired: (session: Session) => void;
  onRefused: (why: string) => void;
}) {
  const [failed, setFailed] = createSignal(false);
  const connect = async () => {
    const result = await pair(props.grant);
    switch (result.kind) {
      case "paired":
        return props.onPaired(result.session);
      case "expired":
        return props.onRefused("That link expired.");
      case "refused":
        return props.onRefused("That link was already used or replaced by a newer one.");
      case "failed":
        return setFailed(true);
    }
  };
  return (
    <main class="welcome">
      <h1>Pair this browser</h1>
      <Show when={failed()}>
        <p class="notice">Mira didn't answer. Check that it's open.</p>
      </Show>
      <Button class="primary" onClick={connect}>
        Connect
      </Button>
    </main>
  );
}

function useVisibility(): Accessor<boolean> {
  const [visible, setVisible] = createSignal(document.visibilityState === "visible");
  const update = () => setVisible(document.visibilityState === "visible");
  document.addEventListener("visibilitychange", update);
  onCleanup(() => document.removeEventListener("visibilitychange", update));
  return visible;
}

function useNow(visible: Accessor<boolean>): Accessor<number> {
  const [now, setNow] = createSignal(Date.now());
  createEffect(visible, (on) => {
    if (!on) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  });
  return now;
}

function apply(items: readonly Item[], event: LogEvent): readonly Item[] {
  const next = event.reset === undefined ? [...items] : [];
  const first = event.lines?.[0];
  if (event.gap === true && first !== undefined) {
    next.push({ kind: "gap", key: `gap-${first.id}` });
  }
  const repeat = event.repeat;
  if (repeat !== undefined) {
    const index = next.findLastIndex((item) => item.kind === "line" && item.line.id === repeat.id);
    if (index >= 0) next[index] = { kind: "line", line: repeat };
  }
  for (const line of event.lines ?? []) next.push({ kind: "line", line });
  return next.length > KEEP_LINES ? next.slice(-KEEP_LINES) : next;
}

function Dashboard(props: { session: Session; onSignedOut: (token: string) => void }) {
  void Controls.preload();
  const [snapshot, setSnapshot] = createSignal<Snapshot | null>(null);
  const [live, setLive] = createSignal(false);
  const [outdated, setOutdated] = createSignal(false);
  const [selected, setSelected] = createSignal<string | null>(null);
  const [items, setItems] = createSignal<readonly Item[]>([]);
  const [logClosed, setLogClosed] = createSignal(false);
  const visible = useVisibility();
  const now = useNow(visible);
  let list: HTMLElement | undefined;
  let listScroll = 0;
  const controlling = () => !outdated();

  createEffect(
    () => ({ token: props.session.token, tab: selected(), visible: visible() }),
    ({ token, tab, visible }) => {
      setItems([]);
      setLogClosed(false);
      if (!visible) return;
      const fiber = Effect.runFork(
        follow(token, tab, {
          snapshot: (next) => {
            setSnapshot(next);
            setLive(true);
          },
          log: (event) => {
            if (event.closed === true) setLogClosed(true);
            else setItems((items) => apply(items, event));
          },
          lost: () => setLive(false),
        }).pipe(
          Effect.catchTags({
            Unauthorized: () => Effect.sync(() => props.onSignedOut(token)),
            Outdated: () => Effect.sync(() => setOutdated(true)),
          }),
        ),
      );
      return () => void Effect.runFork(Fiber.interrupt(fiber));
    },
  );

  const row = createMemo(() => {
    const id = selected();
    return snapshot()?.tabs.find((tab) => tab.id === id) ?? null;
  });

  const open = (id: string | null) => {
    if (id !== null && selected() === null) listScroll = list?.scrollTop ?? 0;
    setSelected(id);
  };
  const back = () => {
    setSelected(null);
    flush();
    list?.scrollTo({ top: listScroll });
  };

  return (
    <div class="app" data-view={selected() === null ? "list" : "detail"}>
      <header class="bar">
        <span class="brand">Mira</span>
        <span class="connection" data-live={live() ? "" : undefined}>
          {live() ? "Live" : snapshot() === null ? "Connecting…" : "Mira unreachable"}
        </span>
      </header>
      <Show when={outdated()}>
        <div class="banner" role="status">
          <span>Mira was updated.</span>
          <Button onClick={() => location.reload()}>Reload</Button>
        </div>
      </Show>
      <div class="panes" data-stale={live() ? undefined : ""}>
        <section class="list" ref={(element) => (list = element)}>
          <Show when={snapshot()} fallback={<p class="empty">Connecting to Mira…</p>}>
            {(current) => (
              <>
                <Show when={(current().setups?.length ?? 0) > 0}>
                  <section class="setups" aria-labelledby="setups-title">
                    <h2 class="section-title" id="setups-title">
                      Setups
                    </h2>
                    <ul class="setup-list">
                      <For
                        each={current().setups ?? []}
                        keyed={(setup: Setup) => `${setup.id}:${setup.name}`}
                      >
                        {(setup) => (
                          <li class="setup">
                            <span class="tab-title">{setup().name}</span>
                            <span class="tab-meta">{progress(setup())}</span>
                            <Show when={controlling()}>
                              <Loading fallback={null}>
                                <SetupControls
                                  setup={setup()}
                                  token={props.session.token}
                                  onSignedOut={props.onSignedOut}
                                />
                              </Loading>
                            </Show>
                          </li>
                        )}
                      </For>
                    </ul>
                  </section>
                  <h2 class="section-title">Tabs</h2>
                </Show>
                <Show
                  when={current().tabs.length > 0}
                  fallback={<p class="empty">No tabs are open in Mira.</p>}
                >
                  <Listbox
                    aria-label="Tabs"
                    class="tabs"
                    value={selected()}
                    onValueChange={(value) => open(value)}
                  >
                    <For each={current().tabs} keyed={(tab: Row) => tab.id}>
                      {(tab) => (
                        <ListboxItem value={tab().id} label={tab().title} class="tab">
                          <span class="dot" data-tone={tone(tab())} aria-hidden="true" />
                          <span class="tab-text">
                            <span class="tab-title">{tab().title}</span>
                            <span class="tab-meta">
                              {[tab().setup, login(tab()), script(tab(), now()), queue(tab())]
                                .filter((part) => part !== undefined && part !== null)
                                .join(" · ")}
                            </span>
                            <Show when={tab().script?.activity}>
                              {(activity) => <span class="tab-activity">{activity()}</span>}
                            </Show>
                          </span>
                        </ListboxItem>
                      )}
                    </For>
                  </Listbox>
                </Show>
              </>
            )}
          </Show>
        </section>
        <section class="detail">
          <Show
            when={row()}
            fallback={
              <Show
                when={selected() !== null}
                fallback={<p class="empty">Choose a tab to see its script log.</p>}
              >
                <article class="tab-detail">
                  <header class="detail-head">
                    <Button class="back" onClick={back} aria-label="Back to tabs">
                      ‹ Tabs
                    </Button>
                  </header>
                  <p class="empty">This tab closed.</p>
                </article>
              </Show>
            }
          >
            {(row) => (
              <Detail
                row={row()}
                now={now()}
                items={items()}
                closed={logClosed()}
                onBack={back}
                controls={
                  controlling() ? (
                    <Loading fallback={null}>
                      <Controls
                        row={row()}
                        token={props.session.token}
                        onSignedOut={props.onSignedOut}
                      />
                    </Loading>
                  ) : null
                }
              />
            )}
          </Show>
        </section>
      </div>
    </div>
  );
}

function Detail(props: {
  row: Row;
  now: number;
  items: readonly Item[];
  closed: boolean;
  onBack: () => void;
  controls: JSX.Element;
}) {
  let log: HTMLOListElement | undefined;
  let stick = true;
  createEffect(
    () => props.items,
    () => {
      if (stick && log !== undefined) log.scrollTop = log.scrollHeight;
    },
  );
  const facts = () =>
    [
      ["Status", login(props.row)],
      ["Setup", props.row.setup ?? null],
      ["Server", props.row.server ?? null],
      ["Map", place(props.row)],
      ["Character", character(props.row)],
      ["Script", script(props.row, props.now)],
      ["Queue", queue(props.row)],
    ].filter((fact): fact is [string, string] => fact[1] !== null);
  return (
    <article class="tab-detail">
      <header class="detail-head">
        <Button class="back" onClick={() => props.onBack()} aria-label="Back to tabs">
          ‹ Tabs
        </Button>
        <h1>{props.row.title}</h1>
      </header>
      <dl class="facts">
        <For each={facts()} keyed={(fact: [string, string]) => fact[0]}>
          {(fact) => (
            <div class="fact">
              <dt>{fact()[0]}</dt>
              <dd>{fact()[1]}</dd>
            </div>
          )}
        </For>
        <Show when={props.row.script?.activity}>
          {(activity) => (
            <div class="fact activity">
              <dt>Activity</dt>
              <dd>{activity()}</dd>
            </div>
          )}
        </Show>
      </dl>
      {props.controls}
      <h2 class="log-title">Script log</h2>
      <ol
        class="log"
        ref={(element) => (log = element)}
        onScroll={(event) => {
          const target = event.currentTarget;
          stick = target.scrollHeight - target.scrollTop - target.clientHeight < 24;
        }}
      >
        <For
          each={props.items}
          keyed={(item: Item) => (item.kind === "gap" ? item.key : `${item.line.id}`)}
        >
          {(item) => (
            <Show
              when={item().kind === "line" ? (item() as { line: Line }).line : null}
              fallback={<li class="gap">Older lines were skipped.</li>}
            >
              {(line) => (
                <li class="line" data-level={line().level} data-run={line().run ? "" : undefined}>
                  <time>{clock(line().at)}</time>
                  <span class="text">
                    {line().text}
                    <Show when={(line().repeats ?? 1) > 1}>
                      <span class="repeats"> ×{line().repeats}</span>
                    </Show>
                  </span>
                  <Show when={line().detail}>
                    {(detail) => <pre class="detail-text">{detail()}</pre>}
                  </Show>
                </li>
              )}
            </Show>
          )}
        </For>
        <Show when={props.closed}>
          <li class="gap">This tab's log isn't available anymore.</li>
        </Show>
        <Show when={!props.closed && props.items.length === 0}>
          <li class="gap">Nothing logged yet.</li>
        </Show>
      </ol>
    </article>
  );
}
