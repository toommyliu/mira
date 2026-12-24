import { announce } from "@ui-sdk/core";
import { Button } from "@ui-sdk/solid/button";
import {
  Dialog,
  DialogBackdrop,
  DialogClose,
  DialogContent,
  DialogTitle,
} from "@ui-sdk/solid/dialog";
import { Input, InputClear, InputGroup } from "@ui-sdk/solid/input";
import {
  Popover,
  PopoverContent,
  PopoverDescription,
  PopoverTitle,
  PopoverTrigger,
} from "@ui-sdk/solid/popover";
import { useShortcut } from "@ui-sdk/solid/shortcuts";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";

import type { LogLine, QueuedJob } from "./api.ts";
import { BlockerCard, REPAIR_LABEL, ServerPicker } from "./blocker.tsx";
import { clock, count, scriptTime } from "./facts.ts";
import {
  type Member,
  type MemberKey,
  type Scope,
  type Simple,
  backLabel,
  can,
  find,
  fixOf,
  simpleOrder,
  tabTarget,
} from "./fleet.ts";
import { keepFocusInOrder, recoverFocus } from "./focus.ts";
import { type Log, type LogItem, TRIMMED, createLogScroll, logText, searchLog } from "./log.ts";
import { usePhone } from "./phone.ts";
import type { RunRequest } from "./run.tsx";
import { saveText } from "./save.ts";
import { Scroller } from "./scroller.tsx";
import {
  Act,
  Blocked,
  type Confirmation,
  ConfirmOrders,
  Icon,
  PaneTop,
  StatusWord,
  Toned,
  useRemote,
} from "./ui.tsx";

export function AccountView(props: {
  memberKey: MemberKey;
  back: Scope;
  log: Log;
  onBack: () => void;
  onRun: (request: RunRequest) => void;
}) {
  const remote = useRemote();
  const phone = usePhone();
  const member = createMemo(() => find(remote.members(), props.memberKey));
  return (
    <section class="account" aria-labelledby="pane-title" ref={recoverFocus()}>
      <PaneTop>
        <Button class="crumb" onClick={() => props.onBack()}>
          <Icon name="back" />
          <span>{backLabel(remote.fleet(), props.back, phone() ? "Accounts" : "Overview")}</span>
        </Button>
      </PaneTop>
      <Show
        when={member()}
        fallback={
          <p class="empty" id="pane-title" tabindex={-1}>
            This tab closed.
          </p>
        }
      >
        {(current) => (
          <>
            <Header member={current()} />
            <Actions
              member={current()}
              onRun={() => props.onRun({ kind: "member", key: current().key })}
            />
            <BlockerCard member={current()} />
            <Queue member={current()} />
            <LogPanel name={current().name} log={props.log} open={current().row.tabId !== null} />
          </>
        )}
      </Show>
    </section>
  );
}

function Header(props: { member: Member }) {
  const remote = useRemote();
  const row = () => props.member.row;
  const level = () => {
    const known = row().character?.level;
    return known ? `level ${known}` : null;
  };
  const progress = () =>
    [scriptTime(row(), remote.now()), row().script?.activity].filter(Boolean).join(" · ");
  return (
    <header class="account-head">
      <div class="account-title">
        <h1 id="pane-title" tabindex={-1}>
          {props.member.name}
        </h1>
        <StatusWord row={row()} />
      </div>
      <dl class="facts">
        <Fact label="Server" value={row().place?.server} />
        <Fact label="Map" value={row().place?.area} note={row().place?.cell} />
        <Fact label="Class" value={row().character?.class} note={level()} />
        <Fact
          label="Script"
          value={row().script?.name}
          note={progress()}
          path={row().script?.path}
        />
      </dl>
    </header>
  );
}

type Text = string | null | undefined;

function Fact(props: { label: string; value: Text; note?: Text; path?: Text }) {
  return (
    <Show when={props.value}>
      {(value) => (
        <>
          <dt>{props.label}</dt>
          <dd>
            <Show when={props.path} fallback={<span class="fact-value">{value()}</span>}>
              {(path) => (
                <Popover>
                  <PopoverTrigger class="fact-value reveal" ref={recoverFocus()}>
                    {value()}
                  </PopoverTrigger>
                  <PopoverContent
                    class="popover script-popover"
                    side="bottom"
                    align="start"
                    sideOffset={4}
                  >
                    <PopoverTitle>{value()}</PopoverTitle>
                    <PopoverDescription>{path()}</PopoverDescription>
                  </PopoverContent>
                </Popover>
              )}
            </Show>
            <Show when={props.note}>{(note) => <span class="fact-note muted">{note()}</span>}</Show>
          </dd>
        </>
      )}
    </Show>
  );
}

function Actions(props: { member: Member; onRun: () => void }) {
  const remote = useRemote();
  const [confirming, setConfirming] = createSignal<Confirmation | null>(null);
  const [picking, setPicking] = createSignal(false);
  const row = () => props.member.row;
  const fix = createMemo(() => fixOf(row()));
  const shows = (action: "launch" | "login" | "restart" | "stop" | "close" | "select_server") => {
    if (!can(row(), action)) return false;
    const current = fix();
    if (current.kind === "repair" && current.action === action) return false;
    return !(current.kind === "server" && action === "select_server");
  };
  const runnable = () => can(row(), "run") || can(row(), "replace") || can(row(), "enqueue");
  const simple = (action: Simple) => {
    const order = simpleOrder(props.member, remote.fleet(), action);
    return order === null ? undefined : remote.act(order);
  };
  const confirm = (kind: "stop" | "close") => {
    const fleet = remote.fleet();
    const order = simpleOrder(props.member, fleet, kind);
    if (order === null) return;
    const { name } = props.member;
    const script = row().script;
    const { paused, waiting } = row().queue;
    const holdsQueue = !paused && waiting.length > 0;
    setConfirming({
      instance: fleet.instance,
      orders: [order],
      ...(kind === "stop"
        ? {
            title: `Stop ${script?.name ?? "the script"}?`,
            body: holdsQueue
              ? `${name} stays logged in and its queue pauses.`
              : `${name} stays logged in.`,
            confirm: "Stop script",
          }
        : {
            title: `Close ${name}?`,
            body: script === null ? "The game closes." : "The game closes and its script stops.",
            confirm: "Close tab",
          }),
    });
  };
  return (
    <div class="actions account-actions">
      <Show when={shows("launch")}>
        <Act variant="outline" onPress={() => simple("launch")}>
          <Icon name="launch" />
          {REPAIR_LABEL.launch}
        </Act>
      </Show>
      <Show when={shows("login")}>
        <Act variant="outline" onPress={() => simple("login")}>
          <Icon name="login" />
          {REPAIR_LABEL.login}
        </Act>
      </Show>
      <Show when={runnable()}>
        <Act variant="outline" onPress={props.onRun}>
          <Icon name="play" />
          Run…
        </Act>
      </Show>
      <Show when={shows("stop")}>
        <Act variant="outline" onPress={() => confirm("stop")}>
          <Icon name="stop" />
          Stop
        </Act>
      </Show>
      <Show when={shows("restart")}>
        <Act variant="outline" onPress={() => simple("restart")}>
          <Icon name="restart" />
          {REPAIR_LABEL.restart}
        </Act>
      </Show>
      <Show when={shows("select_server")}>
        <Act variant="outline" onPress={() => setPicking(true)}>
          <Icon name="server" />
          Server…
        </Act>
      </Show>
      <Show when={shows("close")}>
        <Act variant="outline" onPress={() => confirm("close")}>
          <Icon name="close" />
          Close
        </Act>
      </Show>
      <ConfirmOrders confirmation={confirming()} onClose={() => setConfirming(null)} />
      <Dialog open={picking()} onOpenChange={setPicking} presentation="auto">
        <DialogBackdrop class="backdrop" />
        <DialogContent class="dialog narrow">
          <div class="dialog-head">
            <DialogTitle class="dialog-title">Server for {props.member.name}</DialogTitle>
          </div>
          <Scroller class="dialog-scroll">
            <Blocked class="note" />
            <ServerPicker member={props.member} onPicked={() => setPicking(false)} />
          </Scroller>
          <DialogClose class="btn icon dialog-close" data-variant="ghost" aria-label="Close">
            <Icon name="close" />
          </DialogClose>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function Queue(props: { member: Member }) {
  const remote = useRemote();
  const [confirming, setConfirming] = createSignal<Confirmation | null>(null);
  createEffect(
    () =>
      props.member.key.kind === "account"
        ? `a:${props.member.key.id}`
        : `t:${props.member.key.tabId}`,
    () => {
      setConfirming(null);
    },
  );
  const row = () => props.member.row;
  const waiting = () => row().queue.waiting;
  keepFocusInOrder(".queue-list", () => waiting().map((job) => job.id));
  const tab = () => tabTarget(row());
  const toggle = () => (row().queue.paused ? "resume_queue" : "pause_queue");
  const playOrPause = () => {
    const target = tab();
    return target === null ? undefined : remote.act({ type: toggle(), ...target });
  };
  const confirmSkip = () => {
    const target = tab();
    const next = waiting()[0];
    if (target === null || next === undefined) return;
    const name = row().script?.name;
    setConfirming({
      instance: remote.fleet().instance,
      orders: [{ type: "skip_current", ...target }],
      title: `Skip ${name ?? "the current script"} on ${props.member.name}?`,
      body: `${name ?? "The current script"} stops and ${next.name} starts.`,
      confirm: "Skip script",
    });
  };
  const confirmClear = () => {
    const target = tab();
    if (target === null) return;
    setConfirming({
      instance: remote.fleet().instance,
      orders: [{ type: "clear_queue", ...target }],
      title: `Clear ${props.member.name}'s queue?`,
      body: `${count(waiting().length, "waiting script leaves", "waiting scripts leave")} the queue, and finished queue history is cleared too.`,
      confirm: "Clear queue",
    });
  };
  const move = async (job: QueuedJob, by: -1 | 1) => {
    const target = tab();
    const list = waiting();
    const at = list.indexOf(job) + by;
    const to = list[at];
    if (target === null || to === undefined) return;
    const sent = await remote.act({
      type: "move_queued",
      jobId: job.id,
      toIndex: to.index,
      ...target,
    });
    if (sent.kind === "ok") announce(`${job.name}, ${at + 1} of ${list.length}`);
  };
  const remove = (job: QueuedJob) => {
    const target = tab();
    return target === null
      ? undefined
      : remote.act({ type: "remove_queued", jobId: job.id, ...target });
  };
  const removeAt = (at: number) => {
    const left = document.querySelectorAll<HTMLElement>(".queue-remove");
    return left[at] ?? left[left.length - 1];
  };
  return (
    <Show when={waiting().length > 0}>
      <section class="queue" aria-labelledby="queue-title">
        <div class="panel-head">
          <h2 id="queue-title">Up next</h2>
          <Show when={row().queue.paused}>
            <span class="status muted">Paused</span>
          </Show>
          <div class="queue-actions">
            <Act
              variant="ghost"
              class="icon"
              label="Skip"
              disabled={!can(row(), "skip_current")}
              onPress={confirmSkip}
            >
              <Icon name="skip" />
            </Act>
            <Act
              variant={row().queue.paused ? "secondary" : "ghost"}
              class="icon"
              label={row().queue.paused ? "Resume" : "Pause"}
              disabled={!can(row(), toggle())}
              onPress={playOrPause}
            >
              <Icon name={row().queue.paused ? "play" : "pause"} />
            </Act>
            <Act
              variant="ghost"
              class="icon"
              label="Clear"
              disabled={!can(row(), "clear_queue")}
              onPress={confirmClear}
            >
              <Icon name="clear" />
            </Act>
          </div>
        </div>
        <ol class="queue-list">
          <For each={waiting()} keyed={(job: QueuedJob) => job.id}>
            {(job, at) => (
              <li
                class="queue-row"
                onKeyDown={(event) => {
                  if (!event.altKey || !can(row(), "move_queued")) return;
                  if (event.key === "ArrowUp" && at() > 0) {
                    event.preventDefault();
                    void move(job(), -1);
                  }
                  if (event.key === "ArrowDown" && at() < waiting().length - 1) {
                    event.preventDefault();
                    void move(job(), 1);
                  }
                }}
              >
                <span class="queue-index muted tnum">{at() + 1}</span>
                <span class="queue-name">{job().name}</span>
                <span class="queue-tools">
                  <Show when={can(row(), "move_queued")}>
                    <Act
                      variant="ghost"
                      class="icon"
                      label={`Move ${job().name} up`}
                      tip="Move up"
                      shortcut="alt+arrowup"
                      disabled={at() === 0}
                      onPress={() => move(job(), -1)}
                    >
                      <Icon name="up" />
                    </Act>
                    <Act
                      variant="ghost"
                      class="icon"
                      label={`Move ${job().name} down`}
                      tip="Move down"
                      shortcut="alt+arrowdown"
                      disabled={at() === waiting().length - 1}
                      onPress={() => move(job(), 1)}
                    >
                      <Icon name="down" />
                    </Act>
                  </Show>
                  <Show when={can(row(), "remove_queued")}>
                    <Act
                      variant="ghost"
                      class="icon queue-remove"
                      label={`Remove ${job().name} from the queue`}
                      tip="Remove"
                      onPress={() => remove(job())}
                      next={() => removeAt(at())}
                    >
                      <Icon name="trash" />
                    </Act>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ol>
        <ConfirmOrders confirmation={confirming()} onClose={() => setConfirming(null)} />
      </section>
    </Show>
  );
}

const itemKey = (item: LogItem) => (item.kind === "line" ? `line-${item.line.id}` : item.key);

const COPIED_MS = 1_500;
const TIME_WIDTH = `${clock(0).length}ch`;

function selectingIn(element: HTMLElement) {
  const selection = getSelection();
  return selection !== null && !selection.isCollapsed && selection.containsNode(element, true);
}

function LogActions(props: { name: string; items: readonly LogItem[] }) {
  const remote = useRemote();
  const [copied, setCopied] = createSignal(false);
  createEffect(copied, (on) => {
    if (!on) return;
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  });
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(logText(props.items));
    } catch {
      remote.fail("Couldn't copy the log. Allow clipboard access for this page and try again.");
      return;
    }
    setCopied(true);
    announce("Log copied");
  };
  const save = async () => {
    const day = new Date().toLocaleDateString("en-CA");
    try {
      await saveText(`${props.name} log ${day}.txt`, logText(props.items));
    } catch {
      remote.fail("Couldn't save the log. Try again in a different folder.");
    }
  };
  const empty = () => props.items.length === 0;
  return (
    <>
      <Act
        variant="ghost"
        class="icon"
        offline
        label={copied() ? "Copied" : "Copy"}
        disabled={empty()}
        onPress={copy}
      >
        <Icon name={copied() ? "check" : "copy"} />
      </Act>
      <Act variant="ghost" class="icon" offline label="Export" disabled={empty()} onPress={save}>
        <Icon name="download" />
      </Act>
    </>
  );
}

function LogPanel(props: { name: string; log: Log; open: boolean }) {
  const scroll = createLogScroll();
  const [query, setQuery] = createSignal("");
  const [clicked, setClicked] = createSignal(false);
  const shown = createMemo(() => searchLog(props.log.items, query()));
  let list: HTMLDivElement | undefined;
  let search: HTMLInputElement | undefined;
  useShortcut(
    "/",
    () => {
      search?.focus();
      search?.select();
    },
    { when: () => document.activeElement === list },
  );
  const follow = () => {
    if (list !== undefined && !selectingIn(list)) scroll.follow(props.log, list);
  };
  createEffect(shown, follow);
  createEffect(query, () => {
    scroll.resume();
    follow();
  });
  const resized = new ResizeObserver(follow);
  onCleanup(() => resized.disconnect());
  const empty = () => {
    if (props.log.items.length > 0) return "No matching output.";
    return props.open && !props.log.closed ? "No output yet." : "Open the game to see its log.";
  };
  return (
    <section class="log" aria-labelledby="log-title">
      <div class="panel-head">
        <h2 id="log-title">Log</h2>
        <span class="grow" />
        <InputGroup class="search">
          <Icon name="search" />
          <Input
            class="search-input"
            type="search"
            aria-label="Search output"
            ref={(element) => {
              search = element;
            }}
            value={query()}
            onValueChange={(value) => setQuery(value)}
          />
          <InputClear class="search-clear" aria-label="Clear search">
            <Icon name="close" />
          </InputClear>
        </InputGroup>
        <LogActions name={props.name} items={shown()} />
      </div>
      <Scroller
        class="log-list"
        style={{ "--time": TIME_WIDTH }}
        ref={[
          (element) => {
            list = element;
            resized.observe(element);
          },
          recoverFocus(),
        ]}
        tabindex={0}
        role="log"
        aria-labelledby="log-title"
        data-clicked={clicked() ? "" : undefined}
        onPointerDown={() => setClicked(true)}
        onBlur={(event) => {
          const windowLostFocus = document.activeElement === event.currentTarget;
          if (!windowLostFocus) setClicked(false);
        }}
        onScroll={(event) => scroll.onScroll(props.log.tab, event.currentTarget)}
      >
        <Show when={shown().length > 0} fallback={<p class="empty">{empty()}</p>}>
          <For each={shown()} keyed={itemKey}>
            {(item) => <LogRow item={item()} />}
          </For>
        </Show>
        <Show when={props.log.closed && props.log.items.length > 0}>
          <p class="log-note muted">This tab closed.</p>
        </Show>
      </Scroller>
    </section>
  );
}

const LEVEL_ICON = { warn: "alert", error: "failed" } as const;
const alarm = (level: LogLine["level"]) => (level === "warn" || level === "error" ? level : null);
const LEVEL_TONE = { debug: "muted", info: "default", warn: "attention", error: "danger" } as const;

function LogRow(props: { item: LogItem }) {
  const line = (): LogLine | null => (props.item.kind === "line" ? props.item.line : null);
  return (
    <Show when={line()} fallback={<p class="log-gap muted">{TRIMMED}</p>}>
      {(current) => (
        <div
          class="log-line"
          data-level={current().level}
          data-run={current().run === true ? "" : undefined}
        >
          <time class="log-time tnum muted">{clock(current().at)}</time>{" "}
          <Show when={alarm(current().level)}>
            {(level) => (
              <Toned class="log-icon" tone={LEVEL_TONE[level()]}>
                <Icon name={LEVEL_ICON[level()]} />
              </Toned>
            )}
          </Show>
          <span class="log-text" data-tone={LEVEL_TONE[current().level]}>
            {current().text}
            <Show when={(current().repeats ?? 1) > 1}>
              <span class="log-repeats muted tnum"> ×{current().repeats}</span>
            </Show>
            <Show when={current().detail}>
              {(detail) => <span class="log-detail muted">{detail()}</span>}
            </Show>
          </span>
        </div>
      )}
    </Show>
  );
}
