import { Button } from "@ui-sdk/solid/button";
import { useShortcut } from "@ui-sdk/solid/shortcuts";
import { Toast, ToastClose, ToastRegion, ToastTitle, createToaster } from "@ui-sdk/solid/toast";
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";

import { type Display, type Fleet, type Session, type SetupId, type Token } from "./api.ts";
import { type Order, type Sent, blocked, send } from "./commands.ts";
import { type Tone, nextRun, sidebarDisplay, span, statusTone, tabRow } from "./facts.ts";
import {
  type Member,
  type MemberKey,
  type Scope,
  backLabel,
  find,
  isOpen,
  keyText,
  members,
  sameKey,
  setupOf,
} from "./fleet.ts";
import { type Log, applyLog, emptyLog } from "./log.ts";
import { AccountView } from "./account.tsx";
import { Overview } from "./overview.tsx";
import { RunDialog, type RunRequest } from "./run.tsx";
import { SetupDialog } from "./setup.tsx";
import { type Link, type Page, openStream } from "./stream.ts";
import { type View, hashOf, parseView } from "./route.ts";
import { Act, Icon, type Remote, RemoteContext, Toned, problem, useRemote } from "./ui.tsx";

const TICK_MS = 10_000;
const MINUTE_MS = 60_000;
const SIDEBAR = "mira.sidebar";
const SIDEBAR_KEYS = /Mac|iPhone|iPad/.test(navigator.platform) ? "control+meta+s" : "control+b";

const page: Page = {
  hidden: () => document.visibilityState === "hidden",
  onChange: (listener) => {
    document.addEventListener("visibilitychange", listener);
    return () => document.removeEventListener("visibilitychange", listener);
  },
};

type Dialog = { kind: "run"; request: RunRequest } | { kind: "setup"; id: SetupId | null };

export function Dashboard(props: { session: Session; onSignedOut: (token: Token) => void }) {
  const token = props.session.token;
  const [link, setLink] = createSignal<Link>({ kind: "connecting" }, { ownedWrite: true });
  const [fleet, setFleet] = createSignal<Fleet | null>(null);
  const [lostAt, setLostAt] = createSignal<number | null>(null, { ownedWrite: true });
  const [log, setLog] = createSignal<Log>(emptyLog(null));
  const [view, setView] = createSignal<View>(parseView(location.hash));
  const [back, setBack] = createSignal<Scope>({ kind: "all" });
  const [dialog, setDialog] = createSignal<Dialog | null>(null);
  const [visible, setVisible] = createSignal(!page.hidden());
  const [now, setNow] = createSignal(Date.now());
  const [sidebar, setSidebar] = createSignal(localStorage.getItem(SIDEBAR) !== "hidden");
  const toaster = createToaster();
  let returnable = false;

  const stream = openStream({
    token,
    page,
    listener: {
      link: (next) => {
        setLink(next);
        setLostAt((at) => (next.kind === "live" ? null : (at ?? Date.now())));
        if (next.kind === "signedOut") props.onSignedOut(token);
      },
      fleet: setFleet,
      log: (event) => setLog((current) => applyLog(current, event)),
    },
  });
  onCleanup(() => stream.close());
  onCleanup(page.onChange(() => setVisible(!page.hidden())));

  const routed = () => {
    const previous = shown();
    const next = parseView(location.hash);
    returnable = next.kind === "member" && previous.kind === "overview";
    if (previous.kind === "overview" && next.kind === "member") setBack(previous.scope);
    setView(next);
  };
  window.addEventListener("hashchange", routed);
  onCleanup(() => window.removeEventListener("hashchange", routed));

  createEffect(visible, (on) => {
    if (!on) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(timer);
  });

  const offline = createMemo(() => {
    const at = lostAt();
    return at === null || now() - at < MINUTE_MS ? null : span(now() - at);
  });

  const all = createMemo(() => {
    const current = fleet();
    return current === null ? [] : members(current);
  });

  const shown = createMemo((): View => {
    const current = view();
    const known = fleet();
    if (current.kind === "overview" && current.scope.kind === "setup" && known !== null) {
      return setupOf(known, current.scope.id) === null
        ? { kind: "overview", scope: { kind: "all" } }
        : current;
    }
    return current;
  });

  const scope = createMemo(() => {
    const current = shown();
    return current.kind === "overview" ? current.scope : null;
  });
  const opened = createMemo(() => {
    const current = shown();
    return current.kind === "member" ? current.key : null;
  });
  const running = () => {
    const current = dialog();
    return current?.kind === "run" ? current : null;
  };
  const editing = () => {
    const current = dialog();
    return current?.kind === "setup" ? current : null;
  };
  const dismiss = (closing: Dialog) => {
    if (dialog() !== closing) return false;
    setDialog(null);
    return true;
  };

  const followed = createMemo(() => {
    const key = opened();
    return key === null ? null : (find(all(), key)?.row.tabId ?? null);
  });
  let viewed: MemberKey | null = null;
  createEffect(
    () => ({ key: opened(), tab: followed() }),
    ({ key, tab }) => {
      const same = key !== null && viewed !== null && sameKey(key, viewed);
      viewed = key;
      stream.follow(tab);
      if (same && tab === null) {
        setLog((current) =>
          current.tab === null ? current : { ...current, tab: null, closed: true },
        );
        return;
      }
      setLog((current) => (same && current.tab === tab ? current : emptyLog(tab)));
    },
  );

  const toggleSidebar = () => {
    const open = !sidebar();
    setSidebar(open);
    localStorage.setItem(SIDEBAR, open ? "open" : "hidden");
  };

  const go = (next: View) => {
    location.hash = hashOf(next);
  };
  const leave = () => {
    if (returnable) {
      history.back();
    } else {
      go({ kind: "overview", scope: back() });
    }
  };

  const sendOrder = async (order: Order, instance = fleet()?.instance ?? null) => {
    const sent = await send({ token, link: link(), instance }, order);
    if (sent.kind === "signedOut") props.onSignedOut(token);
    return sent;
  };

  return (
    <Show
      when={fleet()}
      fallback={
        <main class="welcome">
          <Connection link={link()} offline={offline()} />
        </main>
      }
    >
      {(current) => {
        const report = (sent: Sent) => {
          const text = problem(sent);
          if (text !== null) toaster(text, { type: "error" });
        };
        const remote: Remote = {
          token,
          link,
          fleet: current,
          members: all,
          now,
          blocked: () => blocked(link()),
          send: sendOrder,
          act: async (order, instance) => {
            const sent = await sendOrder(order, instance);
            report(sent);
            return sent;
          },
          report,
          go,
          signOut: () => props.onSignedOut(token),
        };
        return (
          <RemoteContext value={remote}>
            <div class="app" data-view={shown().kind}>
              <div class="topbar lead">
                <SidebarToggle open={sidebar()} onToggle={toggleSidebar} />
                <span class="brand">
                  Mira<span class="brand-web"> Web</span>
                </span>
              </div>
              <Show when={sidebar()}>
                <Sidebar view={shown()} />
              </Show>
              <div class="stage">
                <header class="topbar">
                  <Show when={opened() !== null}>
                    <Button class="crumb phone-back" onClick={leave}>
                      <Icon name="back" />
                      <span>{backLabel(current(), back())}</span>
                    </Button>
                  </Show>
                  <span class="grow" />
                  <Connection link={link()} offline={offline()} />
                </header>
                <Show when={link().kind === "outdated"}>
                  <div class="banner" role="status">
                    <span>Mira was updated. Reload the page to keep going.</span>
                    <Button class="btn" data-variant="primary" onClick={() => location.reload()}>
                      Reload page
                    </Button>
                  </div>
                </Show>
                <main class="pane">
                  <Show when={scope()}>
                    {(scope) => (
                      <Overview
                        scope={scope()}
                        onRun={(request) => setDialog({ kind: "run", request })}
                        onEditSetup={(id) => setDialog({ kind: "setup", id })}
                      />
                    )}
                  </Show>
                  <Show when={opened()}>
                    {(key) => (
                      <AccountView
                        memberKey={key()}
                        back={back()}
                        log={log()}
                        onBack={leave}
                        onRun={(request) => setDialog({ kind: "run", request })}
                      />
                    )}
                  </Show>
                </main>
              </div>
              <Show when={running()} keyed>
                {(run) => <RunDialog request={run.request} onClose={() => dismiss(run)} />}
              </Show>
              <Show when={editing()} keyed>
                {(edit) => (
                  <SetupDialog
                    id={edit.id}
                    onClose={() => dismiss(edit)}
                    onSaved={(id) => {
                      if (dismiss(edit) && id !== null)
                        go({ kind: "overview", scope: { kind: "setup", id } });
                    }}
                    onDeleted={() => {
                      if (dismiss(edit)) go({ kind: "overview", scope: { kind: "all" } });
                    }}
                  />
                )}
              </Show>
              <ToastRegion class="toasts" toaster={toaster} side="bottom" align="start">
                {() => (
                  <Toast class="toast">
                    <Icon name="failed" />
                    <ToastTitle class="toast-title" />
                    <ToastClose class="btn icon" data-variant="ghost" aria-label="Dismiss">
                      <Icon name="close" />
                    </ToastClose>
                  </Toast>
                )}
              </ToastRegion>
            </div>
          </RemoteContext>
        );
      }}
    </Show>
  );
}

function SidebarToggle(props: { open: boolean; onToggle: () => void }) {
  useShortcut(SIDEBAR_KEYS, () => props.onToggle(), {
    when: () => !matchMedia("(max-width: 600px)").matches,
  });
  return (
    <Act
      variant="ghost"
      class="icon sidebar-toggle"
      offline
      label={props.open ? "Hide sidebar" : "Show sidebar"}
      shortcut={SIDEBAR_KEYS}
      onPress={props.onToggle}
    >
      <Icon name={props.open ? "sidebarOpen" : "sidebar"} />
    </Act>
  );
}

function Connection(props: { link: Link; offline: string | null }) {
  return (
    <span class="connection" role="status">
      <Switch>
        <Match when={props.link.kind === "live"}>
          <Icon name="wifi" class="muted" />
          <span class="muted">Connected</span>
        </Match>
        <Match when={props.link.kind === "connecting"}>
          <Icon name="spinner" class="muted" />
          <span class="muted">Connecting…</span>
        </Match>
        <Match when={props.link.kind === "outdated"}>
          <Toned tone="attention">
            <Icon name="alert" />
            Mira was updated
          </Toned>
        </Match>
        <Match when={props.link.kind === "signedOut"}>
          <Toned tone="attention">Signed out</Toned>
        </Match>
        <Match when={true}>
          <Toned tone="attention">
            <Icon name="offline" />
            <span class="tnum">
              Offline
              <Show when={props.offline}>
                {(time) => (
                  <span class="offline-time" aria-live="off">
                    {" "}
                    for {time()}
                  </span>
                )}
              </Show>
            </span>
          </Toned>
        </Match>
      </Switch>
    </span>
  );
}

function Sidebar(props: { view: View }) {
  const remote = useRemote();
  const current = (view: View) => {
    const shown = props.view;
    if (view.kind === "overview" && shown.kind === "overview") {
      return view.scope.kind === shown.scope.kind &&
        (view.scope.kind === "all" ||
          (shown.scope.kind === "setup" && shown.scope.id === view.scope.id))
        ? "page"
        : undefined;
    }
    return view.kind === "member" && shown.kind === "member" && sameKey(view.key, shown.key)
      ? "page"
      : undefined;
  };
  const open = createMemo(() => remote.members().filter((member) => isOpen(member.row)));
  const closed = () => remote.members().filter((member) => !isOpen(member.row));
  const display = createMemo(() =>
    sidebarDisplay(
      remote.fleet().display,
      open().map((member) => member.row),
    ),
  );
  return (
    <nav class="sidebar" aria-label="Mira Web">
      <a
        class="nav"
        href={hashOf({ kind: "overview", scope: { kind: "all" } })}
        aria-current={current({ kind: "overview", scope: { kind: "all" } })}
      >
        <span class="nav-name">Overview</span>
        <span class="muted tnum">{remote.members().length}</span>
      </a>
      <h2 class="section">Setups</h2>
      <For each={remote.fleet().setups} keyed={(setup) => setup.id}>
        {(setup) => {
          const view = (): View => ({ kind: "overview", scope: { kind: "setup", id: setup().id } });
          const sub = (): { text: string; tone: Tone } | null => {
            const value = setup();
            if (value.needsYou > 0) {
              return {
                text: `${value.needsYou} ${value.needsYou === 1 ? "needs" : "need"} you`,
                tone: "attention",
              };
            }
            if (value.running > 0) return { text: `${value.running} running`, tone: "default" };
            return value.planned === null ? null : nextRun(value.planned, remote.now());
          };
          return (
            <a class="nav" href={hashOf(view())} aria-current={current(view())}>
              <span class="nav-text">
                <span class="nav-name">{setup().name}</span>
                <Show when={sub()}>
                  {(line) => (
                    <Toned tone={line().tone} class="nav-sub">
                      {line().text}
                    </Toned>
                  )}
                </Show>
              </span>
              <span class="muted tnum">{setup().members.length}</span>
            </a>
          );
        }}
      </For>
      <h2 class="section">Accounts</h2>
      <For each={open()} keyed={(member: Member) => keyText(member.key)}>
        {(member) => (
          <TabRowLink
            member={member()}
            display={display()}
            current={current({ kind: "member", key: member().key })}
          />
        )}
      </For>
      <Show when={closed().length > 0}>
        <h3 class="subsection">Not open</h3>
        <For each={closed()} keyed={(member: Member) => keyText(member.key)}>
          {(member) => (
            <a
              class="nav"
              href={hashOf({ kind: "member", key: member().key })}
              aria-current={current({ kind: "member", key: member().key })}
            >
              <span class="nav-name">{member().name}</span>
              <Show when={member().row.status !== "notOpen"}>
                <Toned tone={statusTone[member().row.status]} class="nav-fact">
                  {member().row.statusLabel}
                </Toned>
              </Show>
            </a>
          )}
        </For>
      </Show>
    </nav>
  );
}

function TabRowLink(props: { member: Member; display: Display; current: "page" | undefined }) {
  const remote = useRemote();
  const layout = () => tabRow(props.display, props.member.row, remote.now());
  return (
    <a
      class="nav tab-row"
      href={hashOf({ kind: "member", key: props.member.key })}
      aria-current={props.current}
    >
      <span class="tab-line name-line">
        <span class="nav-name">{props.member.name}</span>
        <For each={layout().name}>
          {(shown) => (
            <Toned tone={shown.tone} class="nav-fact tnum">
              {shown.text}
            </Toned>
          )}
        </For>
      </span>
      <For each={layout().lines}>
        {(line) => (
          <span class="tab-line">
            <For each={line.start}>
              {(shown, at) => (
                <>
                  <Show when={at() > 0}>
                    <span class="sep" aria-hidden="true">
                      ·
                    </span>
                  </Show>
                  <Toned tone={shown.tone} class="nav-fact">
                    {shown.text}
                  </Toned>
                </>
              )}
            </For>
            <Show when={line.end}>
              {(end) => (
                <Toned tone={end().tone} class="nav-fact fact-end">
                  {end().text}
                </Toned>
              )}
            </Show>
          </span>
        )}
      </For>
    </a>
  );
}
