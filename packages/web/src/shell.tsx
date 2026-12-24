import { Button } from "@ui-sdk/solid/button";
import { useShortcut, useShortcutHint } from "@ui-sdk/solid/shortcuts";
import { Toast, ToastClose, ToastRegion, ToastTitle, createToaster } from "@ui-sdk/solid/toast";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";

import type { Fleet, Session, SetupId, Token } from "./api.ts";
import { type Order, type Sent, blocked, send } from "./commands.ts";
import { needYou, span } from "./facts.ts";
import {
  type MemberKey,
  type Scope,
  find,
  inScope,
  blocked as memberBlocked,
  members,
  sameKey,
  setupOf,
} from "./fleet.ts";
import { recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import { type Log, applyLog, emptyLog } from "./log.ts";
import { AccountView } from "./account.tsx";
import { type Bucket, Overview } from "./overview.tsx";
import { RunDialog, type RunRequest } from "./run.tsx";
import { Scroller } from "./scroller.tsx";
import { SEARCH_KEYS, SearchDialog } from "./search.tsx";
import { SetupDialog } from "./setup.tsx";
import { SidebarHandle, createSidebarWidth } from "./sidebar.tsx";
import { type Link, type Page, openStream } from "./stream.ts";
import { Setups, SidebarSetups } from "./setups.tsx";
import { ThemeMenu } from "./theme-menu.tsx";
import { type View, parseView, pathOf } from "./route.ts";
import {
  Act,
  Icon,
  PaneStatusContext,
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
  const [view, setView] = createSignal<View>(parseView(location.pathname));
  let entry: Entry = history.state ?? { key: Math.random(), from: null, back: { kind: "all" } };
  history.replaceState(entry, "", pathOf(view()));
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
    const next = parseView(location.pathname);
    const returned: Entry | null = history.state ?? null;
    scrolled.set(entry.key, pane?.scrollTop ?? 0);
    entry = returned ?? {
      key: Math.random(),
      from: pathOf(previous),
      back: previous.kind === "overview" ? previous.scope : back(),
    };
    history.replaceState(entry, "");
    setBack(entry.back);
    setView(next);
    if (returned === null && next.kind !== "member") setFilter(null);
  };
  window.addEventListener("popstate", routed);
  onCleanup(() => window.removeEventListener("popstate", routed));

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
  const listPage = createMemo(() => pathOf({ kind: "overview", scope: scope() ?? back() }));
  const [filter, setFilter] = createSignal<Bucket | null>(() => {
    listPage();
    return null;
  });
  const opened = createMemo(() => {
    const current = shown();
    return current.kind === "member" ? current.key : null;
  });
  const elsewhere = createMemo(() => {
    const known = fleet();
    const here = scope();
    const key = opened();
    const listed = known === null || here === null ? [] : inScope(all(), known, here);
    return all().filter(
      (member) =>
        memberBlocked(member.row) &&
        !listed.includes(member) &&
        (key === null || !sameKey(member.key, key)),
    ).length;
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
    const path = pathOf(next);
    if (path === location.pathname) return;
    history.pushState(null, "", path);
    routed();
  };
  const follow = (event: MouseEvent) => {
    const modified = event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
    if (modified || event.button !== 0 || !(event.target instanceof Element)) return;
    const link = event.target.closest<HTMLAnchorElement>('a[href^="/"]');
    if (link === null) return;
    event.preventDefault();
    go(parseView(link.pathname));
  };
  const parent = createMemo((): View | null => {
    const current = shown();
    if (current.kind === "member") return { kind: "overview", scope: back() };
    if (current.kind !== "overview" || current.scope.kind === "all") return null;
    return phone() ? { kind: "setups" } : { kind: "overview", scope: { kind: "all" } };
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
    if (entry.from === pathOf(to)) history.back();
    else go(to);
  };
  createEffect(
    () => pathOf(shown()),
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
              onClick={follow}
              data-detail={parent() === null ? undefined : ""}
              data-stale={overdue() || link().kind === "outdated" ? "" : undefined}
            >
              <Show when={!phone()}>
                <div class="lead">
                  <SidebarToggle open={sidebar.open()} onToggle={sidebar.toggle} />
                  <Show when={sidebar.open()}>
                    <span class="brand">
                      Mira<span class="brand-web"> Web</span>
                    </span>
                  </Show>
                </div>
                <Show when={sidebar.open()}>
                  <Sidebar
                    scope={opened() === null ? scope() : back()}
                    at={scope() === null ? "true" : "page"}
                    width={sidebar.css()}
                    onAgain={() => setFilter(null)}
                    onSearch={search}
                    onNewSetup={() => setDialog({ kind: "setup", id: null })}
                  >
                    {status()}
                  </Sidebar>
                </Show>
                <SidebarHandle sidebar={sidebar} controls={SIDEBAR_ID} />
              </Show>
              <div class="stage">
                <Show when={phone()}>
                  <header class="topbar">
                    <Sections
                      current={section()}
                      at={parent() === null ? "page" : "true"}
                      onAgain={() => {
                        setFilter(null);
                        toTop();
                      }}
                    />
                    {status()}
                    <Show when={link().kind === "live" && elsewhere() > 0}>
                      <a
                        class="elsewhere"
                        ref={recoverFocus()}
                        href={pathOf({ kind: "overview", scope: { kind: "all" } })}
                      >
                        <NeedYou count={elsewhere()} />
                      </a>
                    </Show>
                    <Act variant="ghost" class="icon" offline label="Search" onPress={search}>
                      <Icon name="search" />
                    </Act>
                    <ThemeMenu />
                  </header>
                </Show>
                <PaneStatusContext
                  value={() => <Show when={!phone() && !sidebar.open()}>{status()}</Show>}
                >
                  <Scroller
                    class="pane"
                    render={(viewport) => <main {...viewport} />}
                    ref={(element) => {
                      pane = element;
                    }}
                  >
                    <Show when={scope()}>
                      {(scope) => (
                        <Overview
                          scope={scope()}
                          filter={filter()}
                          onFilter={(next) => {
                            setFilter(next);
                            toTop();
                          }}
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
                  </Scroller>
                </PaneStatusContext>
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
      class="icon"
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
    <span class="connection" role="status" data-link={props.link.kind}>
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
  scope: Scope | null;
  at: "page" | "true";
  width: string;
  onAgain: () => void;
  onSearch: () => void;
  onNewSetup: () => void;
  children: JSX.Element;
}) {
  const remote = useRemote();
  const keys = useShortcutHint(SEARCH_KEYS);
  const waiting = () => remote.members().filter((member) => memberBlocked(member.row)).length;
  let nav: HTMLElement | undefined;
  createEffect(
    () => (props.scope === null ? null : pathOf({ kind: "overview", scope: props.scope })),
    () => {
      nav?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
    },
  );
  return (
    <div id={SIDEBAR_ID} class="sidebar" style={{ width: props.width }}>
      <Scroller
        class="sidebar-list"
        render={(viewport) => <nav {...viewport} />}
        aria-label="Mira Web"
        ref={(element) => {
          nav = element;
        }}
        onClick={({ target }) => {
          if (target instanceof Element && target.closest('[aria-current="page"]') !== null) {
            props.onAgain();
          }
        }}
      >
        <a
          class="nav"
          href={pathOf({ kind: "overview", scope: { kind: "all" } })}
          aria-current={props.scope?.kind === "all" ? props.at : undefined}
        >
          <Icon name="overview" />
          <span class="nav-name">Overview</span>
          <Show when={waiting() > 0}>
            <NeedYou count={waiting()} />
          </Show>
        </a>
        <Button class="nav" aria-keyshortcuts={keys.ariaKeyshortcuts()} onClick={props.onSearch}>
          <Icon name="search" />
          <span class="nav-name">Search</span>
          <span class="nav-keys" aria-hidden="true">
            {keys.text()}
          </span>
        </Button>
        <SidebarSetups scope={props.scope} at={props.at} onNew={props.onNewSetup} />
      </Scroller>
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
        href={pathOf({ kind: "overview", scope: { kind: "all" } })}
        aria-current={at("accounts")}
        onClick={() => press("accounts")}
      >
        Accounts
      </a>
      <a
        href={pathOf({ kind: "setups" })}
        aria-current={at("setups")}
        onClick={() => press("setups")}
      >
        Setups
      </a>
    </nav>
  );
}

function NeedYou(props: { count: number }) {
  return (
    <span class="need-you tnum" data-tone="attention">
      {needYou(props.count)}
    </span>
  );
}
