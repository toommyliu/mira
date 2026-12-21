import { Button } from "@ui-sdk/solid/button";
import { Dialog, DialogBackdrop, DialogContent, DialogTitle } from "@ui-sdk/solid/dialog";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";

import type { LogLine, QueuedJob } from "./api.ts";
import type { Captured } from "./commands.ts";
import { BlockerCard, REPAIR_LABEL, ServerPicker } from "./blocker.tsx";
import { character, clock, count, place, scriptTime } from "./facts.ts";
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
import { type Log, type LogItem, createLogScroll } from "./log.ts";
import type { RunRequest } from "./run.tsx";
import { Act, Confirm, Icon, StatusWord, Toned, actAll, useRemote } from "./ui.tsx";

export function AccountView(props: {
  memberKey: MemberKey;
  back: Scope;
  log: Log;
  onBack: () => void;
  onRun: (request: RunRequest) => void;
}) {
  const remote = useRemote();
  const member = createMemo(() => find(remote.members(), props.memberKey));
  return (
    <section class="account" aria-labelledby="pane-title">
      <Button class="crumb desktop-back" onClick={() => props.onBack()}>
        <Icon name="back" />
        <span>{backLabel(remote.fleet(), props.back)}</span>
      </Button>
      <Show
        when={member()}
        fallback={
          <p class="empty" id="pane-title">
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
            <LogPanel log={props.log} open={current().row.tabId !== null} />
          </>
        )}
      </Show>
    </section>
  );
}

function Header(props: { member: Member }) {
  const remote = useRemote();
  const row = () => props.member.row;
  const meta = () => [place(row()), character(row())].filter((part) => part !== null).join(" · ");
  const script = () => {
    const name = row().script?.name;
    if (name === null || name === undefined) return null;
    const time = scriptTime(row(), remote.now());
    return time === null ? name : `${name} · ${time}`;
  };
  return (
    <header class="account-head">
      <div class="account-title">
        <h1 id="pane-title">{props.member.name}</h1>
        <StatusWord row={row()} />
      </div>
      <Show when={meta()}>{(text) => <p class="meta">{text()}</p>}</Show>
      <Show when={script() !== null || row().script?.activity}>
        <p class="meta">
          <Show when={script()}>{(text) => <span class="tnum">{text()}</span>}</Show>
          <Show when={script() !== null && row().script?.activity}>
            <span class="sep" aria-hidden="true">
              ·
            </span>
          </Show>
          <Show when={row().script?.activity}>{(text) => <span class="muted">{text()}</span>}</Show>
        </p>
      </Show>
    </header>
  );
}

type Confirming = { kind: "stop" | "close"; captured: Captured } | null;

function Actions(props: { member: Member; onRun: () => void }) {
  const remote = useRemote();
  const [confirming, setConfirming] = createSignal<Confirming>(null);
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
    if (order !== null)
      setConfirming({ kind, captured: { instance: fleet.instance, orders: [order] } });
  };
  const confirmed = async () => {
    const current = confirming();
    if (current !== null) await actAll(remote, current.captured);
  };
  const dismiss = (open: boolean) => {
    if (!open) setConfirming(null);
  };
  return (
    <div class="actions account-actions">
      <Show when={shows("launch")}>
        <Act
          variant={row().blocker === null ? "primary" : "secondary"}
          onPress={() => simple("launch")}
        >
          {REPAIR_LABEL.launch}
        </Act>
      </Show>
      <Show when={shows("login")}>
        <Act onPress={() => simple("login")}>{REPAIR_LABEL.login}</Act>
      </Show>
      <Show when={runnable()}>
        <Act
          variant={row().blocker === null && !can(row(), "launch") ? "primary" : "secondary"}
          onPress={props.onRun}
        >
          Run…
        </Act>
      </Show>
      <Show when={shows("stop")}>
        <Act onPress={() => confirm("stop")}>Stop</Act>
      </Show>
      <Show when={shows("restart")}>
        <Act onPress={() => simple("restart")}>{REPAIR_LABEL.restart}</Act>
      </Show>
      <Show when={shows("select_server")}>
        <Act onPress={() => setPicking(true)}>Server…</Act>
      </Show>
      <Show when={shows("close")}>
        <Act variant="ghost" onPress={() => confirm("close")}>
          Close
        </Act>
      </Show>
      <Confirm
        open={confirming()?.kind === "stop"}
        onOpenChange={dismiss}
        title={`Stop ${row().script?.name ?? "the script"}?`}
        body={`${props.member.name} stays logged in.`}
        confirm="Stop script"
        onConfirm={confirmed}
      />
      <Confirm
        open={confirming()?.kind === "close"}
        onOpenChange={dismiss}
        title={`Close ${props.member.name}?`}
        body={row().script === null ? "The game closes." : "The game closes and its script stops."}
        confirm="Close tab"
        onConfirm={confirmed}
      />
      <Dialog open={picking()} onOpenChange={setPicking} presentation="auto">
        <DialogBackdrop class="backdrop" />
        <DialogContent class="dialog narrow">
          <div class="dialog-head">
            <DialogTitle class="dialog-title">Server for {props.member.name}</DialogTitle>
          </div>
          <div class="dialog-scroll">
            <ServerPicker member={props.member} onPicked={() => setPicking(false)} />
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function Queue(props: { member: Member }) {
  const remote = useRemote();
  const [confirming, setConfirming] = createSignal<{
    kind: "skip" | "clear";
    captured: Captured;
  } | null>(null);
  const row = () => props.member.row;
  const waiting = () => row().queue.waiting;
  const tab = () => tabTarget(row());
  const queue = (type: "pause_queue" | "resume_queue") => {
    const target = tab();
    return target === null ? undefined : remote.act({ type, ...target });
  };
  const confirm = (kind: "skip" | "clear") => {
    const target = tab();
    if (target === null) return;
    const type = kind === "skip" ? "skip_current" : "clear_queue";
    setConfirming({
      kind,
      captured: { instance: remote.fleet().instance, orders: [{ type, ...target }] },
    });
  };
  const confirmed = async () => {
    const current = confirming();
    if (current !== null) await actAll(remote, current.captured);
  };
  const dismiss = (open: boolean) => {
    if (!open) setConfirming(null);
  };
  const move = (job: QueuedJob, by: -1 | 1) => {
    const target = tab();
    const list = waiting();
    const to = list[list.indexOf(job) + by];
    return target === null || to === undefined
      ? undefined
      : remote.act({ type: "move_queued", jobId: job.id, toIndex: to.index, ...target });
  };
  const current = () => row().script?.name ?? "The current script";
  const remove = (job: QueuedJob) => {
    const target = tab();
    return target === null
      ? undefined
      : remote.act({ type: "remove_queued", jobId: job.id, ...target });
  };
  return (
    <Show when={waiting().length > 0}>
      <section class="panel queue" aria-labelledby="queue-title">
        <div class="panel-head">
          <h2 id="queue-title">Up next</h2>
          <span class="muted tnum">{waiting().length}</span>
          <Show when={row().queue.paused}>
            <span class="muted">· Paused</span>
          </Show>
          <span class="grow" />
          <Show when={can(row(), "resume_queue")}>
            <Act variant="ghost" onPress={() => queue("resume_queue")}>
              Resume queue
            </Act>
          </Show>
          <Show when={can(row(), "pause_queue")}>
            <Act variant="ghost" onPress={() => queue("pause_queue")}>
              Pause queue
            </Act>
          </Show>
          <Show when={can(row(), "skip_current")}>
            <Act
              variant="ghost"
              class="icon"
              label="Stop the current script and start the next"
              onPress={() => confirm("skip")}
            >
              <Icon name="skip" />
            </Act>
          </Show>
          <Show when={can(row(), "clear_queue")}>
            <Act variant="ghost" onPress={() => confirm("clear")}>
              Clear
            </Act>
          </Show>
        </div>
        <ol class="queue-list">
          <For each={waiting()} keyed={(job: QueuedJob) => job.id}>
            {(job, at) => (
              <li
                class="queue-row"
                tabindex={0}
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
                      label="Move up (⌥↑)"
                      reason={at() === 0 ? "Already first" : null}
                      onPress={() => move(job(), -1)}
                    >
                      <Icon name="up" />
                    </Act>
                    <Act
                      variant="ghost"
                      class="icon"
                      label="Move down (⌥↓)"
                      reason={at() === waiting().length - 1 ? "Already last" : null}
                      onPress={() => move(job(), 1)}
                    >
                      <Icon name="down" />
                    </Act>
                  </Show>
                  <Show when={can(row(), "remove_queued")}>
                    <Act
                      variant="ghost"
                      class="icon"
                      label="Remove from queue"
                      onPress={() => remove(job())}
                    >
                      <Icon name="trash" />
                    </Act>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ol>
        <Confirm
          open={confirming()?.kind === "clear"}
          onOpenChange={dismiss}
          title="Clear the queue?"
          body={`${count(waiting().length, "script leaves", "scripts leave")} the queue.`}
          confirm="Clear queue"
          onConfirm={confirmed}
        />
        <Confirm
          open={confirming()?.kind === "skip"}
          onOpenChange={dismiss}
          title={`Skip ${row().script?.name ?? "the current script"}?`}
          body={
            row().queue.paused
              ? `${current()} stops. The queue stays paused.`
              : `${current()} stops and ${waiting()[0]?.name ?? "the next script"} starts.`
          }
          confirm="Skip script"
          onConfirm={confirmed}
        />
      </section>
    </Show>
  );
}

const itemKey = (item: LogItem) => (item.kind === "line" ? `line-${item.line.id}` : item.key);

function LogPanel(props: { log: Log; open: boolean }) {
  const scroll = createLogScroll();
  let list: HTMLDivElement | undefined;
  createEffect(
    () => props.log.items,
    () => {
      if (list !== undefined) scroll.follow(props.log.tab, list);
    },
  );
  return (
    <section class="panel log" aria-labelledby="log-title">
      <div class="panel-head">
        <h2 id="log-title">Log</h2>
      </div>
      <div
        class="log-list"
        ref={(element) => {
          list = element;
        }}
        tabindex={0}
        role="log"
        aria-labelledby="log-title"
        onScroll={(event) => scroll.onScroll(props.log.tab, event.currentTarget)}
      >
        <Show
          when={props.log.items.length > 0}
          fallback={
            <p class="empty">
              {props.open && !props.log.closed ? "No output yet." : "Open the game to see its log."}
            </p>
          }
        >
          <For each={props.log.items} keyed={itemKey}>
            {(item) => <LogRow item={item()} />}
          </For>
        </Show>
        <Show when={props.log.closed && props.log.items.length > 0}>
          <p class="log-note muted">This tab closed.</p>
        </Show>
      </div>
    </section>
  );
}

const LEVEL_ICON = { warn: "alert", error: "failed" } as const;
const alarm = (level: LogLine["level"]) => (level === "warn" || level === "error" ? level : null);
const LEVEL_TONE = { debug: "muted", info: "default", warn: "attention", error: "danger" } as const;

function LogRow(props: { item: LogItem }) {
  const line = (): LogLine | null => (props.item.kind === "line" ? props.item.line : null);
  return (
    <Show when={line()} fallback={<p class="log-gap muted">Older lines were trimmed.</p>}>
      {(current) => (
        <div
          class="log-line"
          data-level={current().level}
          data-run={current().run === true ? "" : undefined}
        >
          <time class="log-time tnum muted">{clock(current().at)}</time>
          <span class="log-icon">
            <Show when={alarm(current().level)}>
              {(level) => (
                <Toned tone={LEVEL_TONE[level()]}>
                  <Icon name={LEVEL_ICON[level()]} />
                </Toned>
              )}
            </Show>
          </span>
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
