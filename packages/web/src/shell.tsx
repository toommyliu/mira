import { Button } from "@ui-sdk/solid/button";
import { useShortcut, useShortcutHint } from "@ui-sdk/solid/shortcuts";
import { Toast, ToastClose, ToastRegion, ToastTitle, createToaster } from "@ui-sdk/solid/toast";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";

import type { Fleet, Session, SetupId, Status, Token } from "./api.ts";
import { type Order, type Sent, blocked, send, sendAll } from "./commands.ts";
import { needWords, span } from "./facts.ts";
import {
  type MemberKey,
  type Scope,
  find,
  inScope,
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
import { createScriptList } from "./scripts.ts";
import { Scroller } from "./scroller.tsx";
import { SEARCH_KEYS, SearchDialog } from "./search.tsx";
import { SetupDialog } from "./setup.tsx";
import { SidebarHandle, createSidebarWidth } from "./sidebar.tsx";
import { type Link, type Page, type ServerDirectory, openStream } from "./stream.ts";
import { Setups, SidebarSetups } from "./setups.tsx";
import { ThemeMenu } from "./theme-menu.tsx";
import {
  ALIASES_KEY,
  type Aliases,
  NO_ALIASES,
  chooseRedact,
  learn,
  mergeAliases,
  redacted,
  saveAliases,
  savedAliasInstance,
  savedAliases,
  savedRedact,
} from "./redact.ts";
import { RedactToggle } from "./redact-toggle.tsx";
import { type Route, type View, parseRoute, pathOf, viewOf } from "./route.ts";
import {
  Act,
  Icon,
  PaneToolsContext,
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
  onOnline: (listener) => {
    window.addEventListener("online", listener);
    return () => window.removeEventListener("online", listener);
  },
};

type Section = "accounts" | "setups";

type Entry = {
  key: number;
  from: string | null;
  back: Scope;
  mode?: "redacted" | "plain";
  instance?: string;
};

function sameView(left: View, right: View): boolean {
  if (left.kind !== right.kind) return false;
  if (left.kind === "setups" && right.kind === "setups") return true;
  if (left.kind === "overview" && right.kind === "overview") {
    return (
      left.scope.kind === right.scope.kind &&
      (left.scope.kind === "all" ||
        (right.scope.kind === "setup" && left.scope.id === right.scope.id))
    );
  }
  return left.kind === "member" && right.kind === "member" && sameKey(left.key, right.key);
}

type Dialog =
  | { kind: "run"; request: RunRequest }
  | { kind: "setup"; id: SetupId | null }
  | { kind: "search" };

export function Dashboard(props: { session: Session; onSignedOut: (token: Token) => void }) {
  const token = props.session.token;
  const scripts = createScriptList(token);
  const [link, setLink] = createSignal<Link>({ kind: "connecting" }, { ownedWrite: true });
  const [fleet, setFleet] = createSignal<Fleet | null>(null);
  const [servers, setServers] = createSignal<ServerDirectory | null>(null);
  const [lostAt, setLostAt] = createSignal<number | null>(null, { ownedWrite: true });
  const [log, setLog] = createSignal<Log>(emptyLog(null));
  const [redacting, setRedacting] = createSignal(savedRedact());
  const [aliasSync, setAliasSync] = createSignal(0);
  const onStorage = (event: StorageEvent) => {
    if (event.key !== ALIASES_KEY && event.key !== null) return;
    const current = fleet();
    if (current === null || savedAliases(current.instance) === null) return;
    setAliasSync((n) => n + 1);
  };
  window.addEventListener("storage", onStorage);
  onCleanup(() => window.removeEventListener("storage", onStorage));
  let aliasInstance: string | null = null;
  let storedAliases: Aliases | null = null;
  let lastSync = 0;
  const aliases = createMemo((known: Aliases = NO_ALIASES) => {
    const sync = aliasSync();
    const fromStorage = sync !== lastSync;
    lastSync = sync;
    const current = fleet();
    if (current === null) return known;
    const shared = savedAliases(current.instance);
    const sameInstance = aliasInstance === current.instance;
    if (!sameInstance) {
      storedAliases = shared;
      aliasInstance = current.instance;
    }
    const base = sameInstance ? mergeAliases(known, shared) : (shared ?? NO_ALIASES);
    if (!redacting() && base === NO_ALIASES) return base;
    const next = learn(base, current);
    const foreignSaved = shared === null && savedAliasInstance() !== null;
    if (
      next !== shared &&
      !(fromStorage && shared === null) &&
      !(foreignSaved && link().kind !== "live")
    ) {
      saveAliases(current.instance, next);
    }
    return next;
  });
  const presented = createMemo(() => {
    const real = fleet();
    if (real === null) return null;
    return { real, shown: redacting() ? redacted(real, aliases()) : real };
  });
  const path = (route: Route) => pathOf(route, redacting() ? aliases() : null);
  const memberKey = (key: MemberKey): string => {
    if (!redacting()) return keyText(key);
    if (key.kind === "tab") return `tab:${key.tabId}`;
    return `alias:${aliases().accounts.get(key.id) ?? 0}`;
  };
  const redact = (on: boolean) => {
    setRedacting(on);
    if (!chooseRedact(on)) toaster("Couldn't save Redact preference.", { type: "error" });
  };
  const modeOf = (): "redacted" | "plain" => (redacting() ? "redacted" : "plain");
  const initial: Entry | null = history.state ?? null;
  const initialRoute = parseRoute(
    location.pathname,
    initial?.mode ? initial.mode === "redacted" : redacting(),
  );
  let coldAlias = initialRoute.kind === "alias";
  const [view, setView] = createSignal<Route>(initialRoute);
  let entry: Entry = initial ?? {
    key: Math.random(),
    from: null,
    back: { kind: "all" },
    mode: modeOf(),
  };
  const [entryKey, setEntryKey] = createSignal(entry.key);
  history.replaceState(entry, "", path(view()));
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
        if (next.kind === "live" && servers()?.stream.instance !== next.instance) setServers(null);
        setLink(next);
        setLostAt((at) => (next.kind === "live" ? null : (at ?? Date.now())));
        if (next.kind === "signedOut") props.onSignedOut(token);
      },
      fleet: setFleet,
      servers: setServers,
      log: (event) => setLog((current) => applyLog(current, event)),
    },
  });
  onCleanup(() => stream.close());
  onCleanup(page.onChange(() => setVisible(!page.hidden())));

  const routed = () => {
    const previous = shown();
    const returned: Entry | null = history.state ?? null;
    const asRedacted = returned?.mode ? returned.mode === "redacted" : redacting();
    const next = parseRoute(location.pathname, asRedacted);
    const currentInstance = fleet()?.instance;
    scrolled.set(entry.key, pane?.scrollTop ?? 0);
    entry = returned ?? {
      key: Math.random(),
      from: previous.kind === "member" ? null : path(previous),
      back: previous.kind === "overview" ? previous.scope : back(),
      mode: modeOf(),
      ...(currentInstance === undefined ? {} : { instance: currentInstance }),
    };
    if (entry.mode === undefined) entry = { ...entry, mode: asRedacted ? "redacted" : "plain" };
    if (entry.instance === undefined && currentInstance !== undefined) {
      entry = { ...entry, instance: currentInstance };
    }
    history.replaceState(entry, "");
    setEntryKey(entry.key);
    setBack(entry.back);
    setView(next);
    setAwaited(null);
    if (returned === null && next.kind !== "member" && next.kind !== "alias") setFilter(null);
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
  const tools = () => (
    <>
      {status()}
      <RedactToggle on={redacting()} onChange={redact} />
      <ThemeMenu />
    </>
  );

  const all = createMemo(() => {
    const current = presented();
    return current === null ? [] : members(current.shown);
  });

  const shown = createMemo((): View => {
    const raw = view();
    const map = aliases();
    const known = presented()?.shown ?? null;
    if (raw.kind === "alias" && known !== null) {
      if (entry.instance !== undefined && entry.instance !== known.instance) {
        return { kind: "overview", scope: { kind: "all" } };
      }
      if (coldAlias) {
        return storedAliases === null
          ? { kind: "overview", scope: { kind: "all" } }
          : viewOf(raw, storedAliases);
      }
    }
    const current = viewOf(raw, map);
    if (current.kind === "overview" && current.scope.kind === "setup" && known !== null) {
      return setupOf(known, current.scope.id) === null
        ? { kind: "overview", scope: { kind: "all" } }
        : current;
    }
    return current;
  });

  createEffect(
    () => ({ raw: view(), known: presented()?.shown ?? null, map: aliases() }),
    ({ raw, known, map }) => {
      if (known === null) return;
      if (entry.instance === undefined) {
        entry = { ...entry, instance: known.instance };
        history.replaceState(entry, "");
      }
      if (raw.kind !== "alias") {
        coldAlias = false;
        return;
      }
      if (entry.instance !== known.instance) {
        coldAlias = false;
        setView({ kind: "overview", scope: { kind: "all" } });
        return;
      }
      const source = coldAlias ? storedAliases : map;
      coldAlias = false;
      const resolved = source === null ? null : viewOf(raw, source);
      setView(
        resolved?.kind === "member" ? resolved : { kind: "overview", scope: { kind: "all" } },
      );
    },
  );

  const scope = createMemo(() => {
    const current = shown();
    return current.kind === "overview" ? current.scope : null;
  });
  const listPage = createMemo(() => path({ kind: "overview", scope: scope() ?? back() }));
  const [filter, setFilter] = createSignal<Status | null>(() => {
    listPage();
    return null;
  });
  const opened = createMemo(() => {
    const current = shown();
    return current.kind === "member" ? current.key : null;
  });
  const elsewhere = createMemo(() => {
    const here = scope();
    if (here?.kind === "all") return 0;
    const key = opened();
    const waiting = all().filter(
      (member) => memberBlocked(member.row) && (key === null || !sameKey(member.key, key)),
    );
    const known = presented()?.shown;
    if (here === null || known === undefined || waiting.length === 0) return waiting.length;
    return waiting.length - inScope(waiting, known, here).length;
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

  const [awaited, setAwaited] = createSignal<SetupId | null>(null);
  const lists = (id: SetupId) => {
    const known = fleet();
    return known !== null && setupOf(known, id) !== null;
  };
  const go = (next: View) => {
    if (next.kind === "overview" && next.scope.kind === "setup" && !lists(next.scope.id)) {
      setAwaited(next.scope.id);
      return;
    }
    setAwaited(null);
    const nextPath = path(next);
    if (nextPath === location.pathname && sameView(shown(), next)) return;
    history.pushState(null, "", nextPath);
    routed();
  };
  createEffect(
    () => {
      const id = awaited();
      return id !== null && lists(id) ? id : null;
    },
    (id) => {
      if (id !== null) go({ kind: "overview", scope: { kind: "setup", id } });
    },
  );
  const follow = (event: MouseEvent) => {
    const modified = event.metaKey || event.ctrlKey || event.shiftKey || event.altKey;
    if (modified || event.defaultPrevented || event.button !== 0) return;
    if (!(event.target instanceof Element)) return;
    const link = event.target.closest<HTMLAnchorElement>('a[href^="/"]');
    if (link === null) return;
    event.preventDefault();
    go(viewOf(parseRoute(link.pathname, redacting()), aliases()));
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
    if (entry.from === path(to)) history.back();
    else go(to);
  };
  createEffect(entryKey, () => {
    if (pane !== undefined) pane.scrollTop = scrolled.get(entry.key) ?? 0;
  });
  createEffect(
    () => ({
      on: redacting(),
      raw: view(),
      canonical: presented() === null ? null : path(shown()),
      currentInstance: fleet()?.instance,
    }),
    ({ on, raw, canonical, currentInstance }) => {
      if (canonical === null || raw.kind === "alias") return;
      const nextMode = on ? "redacted" : "plain";
      const pathChanged = location.pathname !== canonical;
      const metaChanged =
        entry.mode !== nextMode ||
        (currentInstance !== undefined && entry.instance !== currentInstance);
      if (pathChanged || metaChanged) {
        entry = {
          ...entry,
          mode: nextMode,
          ...(currentInstance === undefined ? {} : { instance: currentInstance }),
        };
        history.replaceState(entry, "", canonical);
      }
    },
  );

  const sendOrder = async (order: Order, instance = fleet()?.instance ?? null) => {
    const sent = await send({ token, link: link(), instance }, order);
    if (sent.kind === "signedOut") props.onSignedOut(token);
    return sent;
  };

  return (
    <Show when={presented()} fallback={<main class="welcome">{status()}</main>}>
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
          fleet: () => current().shown,
          servers,
          unredacted: () => current().real,
          redacting,
          members: all,
          now,
          blocked: () => blocked(link()),
          send: sendOrder,
          sendAll: async (jobs) => {
            const instance = fleet()?.instance ?? null;
            const answered = await sendAll({ token, link: link(), instance }, jobs);
            if (answered.some(({ sent }) => sent.kind === "signedOut")) props.onSignedOut(token);
            return answered;
          },
          act: async (order, instance) => {
            const sent = await sendOrder(order, instance);
            report(sent);
            return sent;
          },
          report,
          fail,
          go,
          path,
          memberKey,
          signOut: () => props.onSignedOut(token),
          scripts,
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
                    onEditSetup={(id) => setDialog({ kind: "setup", id })}
                  >
                    {tools()}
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
                        href={path({ kind: "overview", scope: { kind: "all" } })}
                      >
                        <NeedYou count={elsewhere()} />
                      </a>
                    </Show>
                    <Act variant="ghost" class="icon" offline label="Search" onPress={search}>
                      <Icon name="search" />
                    </Act>
                    <RedactToggle on={redacting()} onChange={redact} />
                    <ThemeMenu />
                  </header>
                </Show>
                <PaneToolsContext
                  value={() => (
                    <Show when={!phone() && !sidebar.open()}>
                      <SearchBar onPress={search} />
                      <div class="pane-tools">{tools()}</div>
                    </Show>
                  )}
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
                      <Setups
                        onNew={() => setDialog({ kind: "setup", id: null })}
                        onEdit={(id) => setDialog({ kind: "setup", id })}
                      />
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
                </PaneToolsContext>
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
  onEditSetup: (id: SetupId) => void;
  children: JSX.Element;
}) {
  const remote = useRemote();
  const keys = useShortcutHint(SEARCH_KEYS);
  const waiting = () => remote.members().filter((member) => memberBlocked(member.row)).length;
  let nav: HTMLElement | undefined;
  createEffect(
    () => (props.scope === null ? null : remote.path({ kind: "overview", scope: props.scope })),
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
          href={remote.path({ kind: "overview", scope: { kind: "all" } })}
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
        <SidebarSetups
          scope={props.scope}
          at={props.at}
          onNew={props.onNewSetup}
          onEdit={props.onEditSetup}
        />
      </Scroller>
      <footer class="sidebar-foot">{props.children}</footer>
    </div>
  );
}

function SearchBar(props: { onPress: () => void }) {
  const keys = useShortcutHint(SEARCH_KEYS);
  return (
    <Button
      class="input search-bar"
      aria-keyshortcuts={keys.ariaKeyshortcuts()}
      onClick={props.onPress}
    >
      <Icon name="search" />
      <span class="nav-name">Search</span>
      <span class="nav-keys" aria-hidden="true">
        {keys.text()}
      </span>
    </Button>
  );
}

function Sections(props: { current: Section; at: "page" | "true"; onAgain: () => void }) {
  const remote = useRemote();
  const at = (section: Section) => (props.current === section ? props.at : undefined);
  const press = (section: Section) => {
    if (at(section) === "page") props.onAgain();
  };
  return (
    <nav class="sections" aria-label="Mira Web">
      <a
        href={remote.path({ kind: "overview", scope: { kind: "all" } })}
        aria-current={at("accounts")}
        onClick={() => press("accounts")}
      >
        Accounts
      </a>
      <a
        href={remote.path({ kind: "setups" })}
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
      {props.count} <span class="need-words">{needWords(props.count)}</span>
    </span>
  );
}
