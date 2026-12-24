import { Button } from "@ui-sdk/solid/button";
import { useShortcut, useShortcutHint } from "@ui-sdk/solid/shortcuts";
import { Toast, ToastClose, ToastRegion, ToastTitle, createToaster } from "@ui-sdk/solid/toast";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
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
import type { JSX } from "@solidjs/web";

import { type Display, type Fleet, type Session, type SetupId, type Token } from "./api.ts";
import { type Order, type Sent, blocked, send } from "./commands.ts";
import { sidebarDisplay, span, tabRow } from "./facts.ts";
import {
  type Member,
  type MemberKey,
  type Scope,
  find,
  isOpen,
  keyText,
  blocked as memberBlocked,
  members,
  sameKey,
  setupOf,
} from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import { type Log, applyLog, emptyLog } from "./log.ts";
import { AccountView } from "./account.tsx";
import { Overview } from "./overview.tsx";
import { RunDialog, type RunRequest } from "./run.tsx";
import { SEARCH_KEYS, SearchDialog } from "./search.tsx";
import { SetupDialog } from "./setup.tsx";
import { SidebarHandle, createSidebarWidth } from "./sidebar.tsx";
import { type Link, type Page, openStream } from "./stream.ts";
import { SchedulesPaused, Setups } from "./setups.tsx";
import { ThemeMenu } from "./theme-menu.tsx";
import { type View, hashOf, parseView } from "./route.ts";
import {
  Act,
  Icon,
  Mark,
  type Remote,
  RemoteContext,
  Toned,
  createHoverTip,
  problem,
  useRemote,
} from "./ui.tsx";

const TICK_MS = 10_000;
const MINUTE_MS = 60_000;
const RECONNECT_GRACE_MS = 1_500;
const RECONNECTING_MS = 500;
const SIDEBAR_ID = "sidebar";
const SIDEBAR_KEYS = /Mac|iPhone|iPad/.test(navigator.platform) ? "control+meta+s" : "control+b";

const page: Page = {
  hidden: () => document.visibilityState === "hidden",
  onChange: (listener) => {
    document.addEventListener("visibilitychange", listener);
    return () => document.removeEventListener("visibilitychange", listener);
  },
};

type Section = "accounts" | "setups";

type Entry = { key: number; from: string | null; back: Scope };

type Dialog =
  | { kind: "run"; request: RunRequest }
  | { kind: "setup"; id: SetupId | null }
  | { kind: "search" };

export function Dashboard(props: { session: Session; onSignedOut: (token: Token) => void }) {
  const token = props.session.token;
  const [link, setLink] = createSignal<Link>({ kind: "connecting" }, { ownedWrite: true });
  const [fleet, setFleet] = createSignal<Fleet | null>(null);
  const [lostAt, setLostAt] = createSignal<number | null>(null, { ownedWrite: true });
  const [log, setLog] = createSignal<Log>(emptyLog(null));
  const [view, setView] = createSignal<View>(parseView(location.hash));
  let entry: Entry = history.state ?? { key: Math.random(), from: null, back: { kind: "all" } };
  history.replaceState(entry, "", hashOf(view()));
  const [back, setBack] = createSignal(entry.back);
  const [dialog, setDialog] = createSignal<Dialog | null>(null);
  const [visible, setVisible] = createSignal(!page.hidden());
  const [overdue, setOverdue] = createSignal(false);
  const [now, setNow] = createSignal(Date.now());
  const sidebar = createSidebarWidth();
  const phone = usePhone();
  const toaster = createToaster();
  const scrolled = new Map<number, number>();
  let pane: HTMLElement | undefined;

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
    scrolled.set(entry.key, pane?.scrollTop ?? 0);
    entry = history.state ?? {
      key: Math.random(),
      from: hashOf(previous),
      back: previous.kind === "overview" ? previous.scope : back(),
    };
    history.replaceState(entry, "");
    setBack(entry.back);
    setView(parseView(location.hash));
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

  const connected = createMemo(() => link().kind === "live");
  createEffect(
    () => ({ connected: connected(), visible: visible() }),
    ({ connected, visible }) => {
      if (connected) setOverdue(false);
      if (connected || !visible) return;
      const timer = setTimeout(() => setOverdue(true), RECONNECT_GRACE_MS);
      return () => clearTimeout(timer);
    },
  );
  const reconnect = () =>
    Promise.all([
      stream.reconnect(),
      new Promise((resolve) => setTimeout(resolve, RECONNECTING_MS)),
    ]);

  const status = () => (
    <Connection link={link()} lost={overdue()} offline={offline()} onReconnect={reconnect} />
  );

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
  const searching = () => {
    const current = dialog();
    return current?.kind === "search" ? current : null;
  };
  const search = () => {
    setDialog({ kind: "search" });
  };
  useShortcut(SEARCH_KEYS, search, { when: () => fleet() !== null });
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

  const go = (next: View) => {
    location.hash = hashOf(next);
  };
  const parent = createMemo((): View | null => {
    const current = shown();
    if (current.kind === "member") return { kind: "overview", scope: back() };
    return current.kind === "overview" && current.scope.kind === "setup"
      ? { kind: "setups" }
      : null;
  });
  const section = (): Section => {
    const root = opened() === null ? shown() : parent();
    return root?.kind === "overview" && root.scope.kind === "all" ? "accounts" : "setups";
  };
  const toTop = () => {
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    pane?.scrollTo({ top: 0, behavior: still ? "auto" : "smooth" });
  };
  const leave = () => {
    const to = parent();
    if (to === null) return;
    if (entry.from === hashOf(to)) history.back();
    else go(to);
  };
  createEffect(
    () => hashOf(shown()),
    () => {
      if (pane !== undefined) pane.scrollTop = scrolled.get(entry.key) ?? 0;
    },
  );

  const sendOrder = async (order: Order, instance = fleet()?.instance ?? null) => {
    const sent = await send({ token, link: link(), instance }, order);
    if (sent.kind === "signedOut") props.onSignedOut(token);
    return sent;
  };

  return (
    <Show when={fleet()} fallback={<main class="welcome">{status()}</main>}>
      {(current) => {
        const fail = (text: string) => {
          toaster(text, { type: "error" });
        };
        const report = (sent: Sent) => {
          const text = problem(sent);
          if (text !== null) fail(text);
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
          fail,
          go,
          signOut: () => props.onSignedOut(token),
        };
        return (
          <RemoteContext value={remote}>
            <div
              class="app"
              data-detail={parent() === null ? undefined : ""}
              data-stale={overdue() || link().kind === "outdated" ? "" : undefined}
            >
              <Show when={!phone()}>
                <div class="topbar lead">
                  <SidebarToggle open={sidebar.open()} onToggle={sidebar.toggle} />
                  <span class="brand">
                    Mira<span class="brand-web"> Web</span>
                  </span>
                </div>
                <Show when={sidebar.open()}>
                  <Sidebar view={shown()} width={sidebar.css()} onSearch={search}>
                    {status()}
                  </Sidebar>
                </Show>
                <SidebarHandle sidebar={sidebar} controls={SIDEBAR_ID} />
              </Show>
              <div class="stage">
                <header class="topbar">
                  <Show when={phone()}>
                    <Sections
                      current={section()}
                      at={parent() === null ? "page" : "true"}
                      onAgain={toTop}
                    />
                  </Show>
                  <Show when={phone() || !sidebar.open()}>
                    {status()}
                    <ThemeMenu />
                  </Show>
                </header>
                <main
                  class="pane"
                  ref={(element) => {
                    pane = element;
                  }}
                >
                  <Show when={phone() && parent() === null}>
                    <Button
                      class="btn search-open"
                      data-variant="secondary"
                      ref={recoverFocus()}
                      onClick={search}
                    >
                      <Icon name="search" />
                      Search
                    </Button>
                  </Show>
                  <Show when={opened() === null}>
                    <SchedulesPaused scope={scope()} />
                  </Show>
                  <Show when={scope()}>
                    {(scope) => (
                      <Overview
                        scope={scope()}
                        onBack={leave}
                        onRun={(request) => setDialog({ kind: "run", request })}
                        onEditSetup={(id) => setDialog({ kind: "setup", id })}
                      />
                    )}
                  </Show>
                  <Show when={shown().kind === "setups"}>
                    <Setups onNew={() => setDialog({ kind: "setup", id: null })} />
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
              <Show when={searching()} keyed>
                {(search) => (
                  <SearchDialog
                    onClose={() => dismiss(search)}
                    onRun={(request) => setDialog({ kind: "run", request })}
                    onNewSetup={() => setDialog({ kind: "setup", id: null })}
                  />
                )}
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
                      if (dismiss(edit))
                        go(
                          phone()
                            ? { kind: "setups" }
                            : { kind: "overview", scope: { kind: "all" } },
                        );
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
  useShortcut(SIDEBAR_KEYS, () => props.onToggle());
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

function Connection(props: {
  link: Link;
  lost: boolean;
  offline: string | null;
  onReconnect: () => Promise<unknown>;
}) {
  return (
    <span class="connection" role="status">
      <Switch>
        <Match when={props.link.kind === "live"}>
          <span class="muted">Connected</span>
        </Match>
        <Match when={props.link.kind === "connecting" && !props.lost}>
          <Icon name="spinner" class="muted" />
          <span class="muted">Connecting…</span>
        </Match>
        <Match when={props.link.kind === "outdated"}>
          <Button class="btn" data-variant="ghost" onClick={() => location.reload()}>
            Reload to update
          </Button>
        </Match>
        <Match when={props.link.kind === "signedOut"}>
          <Toned tone="attention">Signed out</Toned>
        </Match>
        <Match when={true}>
          <Offline time={props.offline} onReconnect={props.onReconnect} />
        </Match>
      </Switch>
    </span>
  );
}

function Offline(props: { time: string | null; onReconnect: () => Promise<unknown> }) {
  const recover = recoverFocus();
  const hover = createHoverTip();
  return (
    <Tooltip
      type="description"
      controller={hover.controller}
      onOpenChange={(_, details) => hover.changed(details.reason)}
    >
      <TooltipTrigger
        onPointerLeave={hover.leave}
        render={(trigger) => (
          <Button
            {...trigger}
            ref={[trigger.ref, recover]}
            class="btn"
            data-variant="ghost"
            pendingAnnouncement="Reconnecting"
            onClick={(event: MouseEvent) => {
              const dismiss: unknown = trigger.onClick;
              if (typeof dismiss === "function") dismiss(event);
              return props.onReconnect();
            }}
          />
        )}
      >
        <span class="tnum">
          Offline
          <Show when={props.time}>{(time) => <span aria-live="off"> for {time()}</span>}</Show>
        </span>
      </TooltipTrigger>
      <TooltipContent
        class="tip"
        side="top"
        container={document.body}
        data-pressed={hover.pressed()}
      >
        Reconnect
      </TooltipContent>
    </Tooltip>
  );
}

function Sidebar(props: {
  view: View;
  width: string;
  onSearch: () => void;
  children: JSX.Element;
}) {
  const remote = useRemote();
  const keys = useShortcutHint(SEARCH_KEYS);
  const onScreen = (member: Member) =>
    props.view.kind === "member" && sameKey(member.key, props.view.key);
  const listed = createMemo(() =>
    remote
      .members()
      .filter((member) => isOpen(member.row) || memberBlocked(member.row) || onScreen(member)),
  );
  const display = createMemo(() =>
    sidebarDisplay(
      remote.fleet().display,
      listed().map((member) => member.row),
    ),
  );
  const overview = () => {
    if (props.view.kind === "member") return undefined;
    return props.view.kind === "overview" && props.view.scope.kind === "all" ? "page" : "true";
  };
  let nav: HTMLElement | undefined;
  createEffect(
    () => hashOf(props.view),
    () => {
      nav?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
    },
  );
  return (
    <div id={SIDEBAR_ID} class="sidebar" style={{ width: props.width }}>
      <nav
        class="sidebar-list"
        aria-label="Mira Web"
        ref={(element) => {
          nav = element;
        }}
      >
        <a
          class="nav"
          href={hashOf({ kind: "overview", scope: { kind: "all" } })}
          aria-current={overview()}
        >
          <Icon name="overview" />
          <span class="nav-name">Overview</span>
          <Trouble />
        </a>
        <Button class="nav" aria-keyshortcuts={keys.ariaKeyshortcuts()} onClick={props.onSearch}>
          <Icon name="search" />
          <span class="nav-name">Search</span>
          <span class="nav-keys" aria-hidden="true">
            {keys.text()}
          </span>
        </Button>
        <Show when={listed().length > 0}>
          <h2 class="section">Accounts</h2>
        </Show>
        <For each={listed()} keyed={(member: Member) => keyText(member.key)}>
          {(member) => (
            <TabRowLink
              member={member()}
              display={display()}
              current={onScreen(member()) ? "page" : undefined}
            />
          )}
        </For>
      </nav>
      <footer class="sidebar-foot">
        {props.children}
        <ThemeMenu />
      </footer>
    </div>
  );
}

function Sections(props: { current: Section; at: "page" | "true"; onAgain: () => void }) {
  const at = (section: Section) => (props.current === section ? props.at : undefined);
  const press = (section: Section) => {
    if (at(section) === "page") props.onAgain();
  };
  return (
    <nav class="sections" aria-label="Mira Web">
      <a
        href={hashOf({ kind: "overview", scope: { kind: "all" } })}
        aria-current={at("accounts")}
        onClick={() => press("accounts")}
      >
        Accounts
        <Trouble />
      </a>
      <a
        href={hashOf({ kind: "setups" })}
        aria-current={at("setups")}
        onClick={() => press("setups")}
      >
        Setups
      </a>
    </nav>
  );
}

function Trouble() {
  const remote = useRemote();
  return (
    <Switch>
      <Match when={remote.members().some((member) => member.row.status === "failed")}>
        <Mark icon="failed" tone="danger" label="Something failed" />
      </Match>
      <Match when={remote.members().some((member) => memberBlocked(member.row))}>
        <Mark icon="alert" tone="attention" label="Something needs you" />
      </Match>
    </Switch>
  );
}

function TabRowLink(props: { member: Member; display: Display; current: "page" | undefined }) {
  const remote = useRemote();
  const layout = () => tabRow(props.display, props.member.row, remote.now());
  return (
    <a
      class="nav tab-row"
      ref={recoverFocus()}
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
