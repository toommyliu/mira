import { Button } from "@ui-sdk/solid/button";
import { Input } from "@ui-sdk/solid/input";
import { Popover, PopoverContent, PopoverTrigger } from "@ui-sdk/solid/popover";
import { SegmentedControl, SegmentedControlItem } from "@ui-sdk/solid/segmented-control";
import { Toggle, ToggleGroup } from "@ui-sdk/solid/toggle";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";

import type { Day, Fleet, Instance, Setup, SetupId, Status, Trigger } from "./api.ts";
import { QuickFix } from "./blocker.tsx";
import type { StartConflicts } from "./commands.ts";
import {
  DAYS,
  type Tone,
  character,
  count,
  lastRun,
  names,
  nextRun,
  place,
  scheduleText,
  scriptTime,
  statusTone,
} from "./facts.ts";
import {
  type Member,
  type Scope,
  type Simple,
  blocked,
  can,
  inScope,
  keyText,
  setupOf,
  simpleOrder,
} from "./fleet.ts";
import { keepFocusInOrder, recoverFocus } from "./focus.ts";
import { hashOf } from "./route.ts";
import type { RunRequest } from "./run.tsx";
import {
  Act,
  Answer,
  type Confirmation,
  ConfirmOrders,
  Icon,
  Question,
  StatusWord,
  Toned,
  problem,
  useRemote,
} from "./ui.tsx";

const BUCKETS: readonly { statuses: readonly Status[]; tone: Tone; text: (n: number) => string }[] =
  [
    { statuses: ["running", "starting"], tone: "default", text: (n) => `${n} running` },
    {
      statuses: ["needsYou"],
      tone: "attention",
      text: (n) => `${n} ${n === 1 ? "needs" : "need"} you`,
    },
    { statuses: ["failed"], tone: "danger", text: (n) => `${n} failed` },
    { statuses: ["idle"], tone: "muted", text: (n) => `${n} idle` },
    { statuses: ["done"], tone: "muted", text: (n) => `${n} done` },
    { statuses: ["notOpen"], tone: "muted", text: (n) => `${n} not open` },
  ];

function summary(list: readonly Member[]): { text: string; tone: Tone }[] {
  return BUCKETS.flatMap((bucket) => {
    const n = list.filter((member) => bucket.statuses.includes(member.row.status)).length;
    return n === 0 ? [] : [{ text: bucket.text(n), tone: bucket.tone }];
  });
}

export function Overview(props: {
  scope: Scope;
  onRun: (request: RunRequest) => void;
  onEditSetup: (id: SetupId | null) => void;
}) {
  const remote = useRemote();
  const list = createMemo(() => inScope(remote.members(), remote.fleet(), props.scope));
  const waiting = () => list().filter((member) => blocked(member.row));
  const rest = () => list().filter((member) => !blocked(member.row));
  keepFocusInOrder(".needs-list", () => waiting().map((member) => keyText(member.key)));
  keepFocusInOrder(".cards", () => rest().map((member) => keyText(member.key)));
  const setup = () => {
    const scope = props.scope;
    return scope.kind === "setup" ? setupOf(remote.fleet(), scope.id) : null;
  };
  const parts = createMemo(() => summary(list()));
  return (
    <section class="overview" aria-labelledby="pane-title" ref={recoverFocus()}>
      <ScopePills scope={props.scope} onNewSetup={() => props.onEditSetup(null)} />
      <header class="pane-head">
        <div class="pane-title">
          <h1 id="pane-title" tabindex={-1}>
            {setup()?.name ?? "All accounts"}
          </h1>
          <Show when={setup()?.summary}>
            {(scripts) => <p class="scripts muted">{scripts()}</p>}
          </Show>
          <p class="summary tnum">
            <For each={parts()}>
              {(part, at) => (
                <>
                  <Show when={at() > 0}>
                    <span class="sep" aria-hidden="true">
                      ·
                    </span>
                  </Show>
                  <Toned tone={part.tone}>{part.text}</Toned>
                </>
              )}
            </For>
          </p>
        </div>
        <Show
          when={setup()}
          fallback={
            <FleetActions
              list={list()}
              onRun={() => props.onRun({ kind: "scope", scope: props.scope })}
              onNewSetup={() => props.onEditSetup(null)}
            />
          }
        >
          {(current) => (
            <SetupActions setup={current()} onEdit={() => props.onEditSetup(current().id)} />
          )}
        </Show>
      </header>
      <Show when={setup()}>
        {(current) => (
          <>
            <Progress
              list={list()}
              label={parts()
                .map((part) => part.text)
                .join(", ")}
            />
            <Schedule setup={current()} />
          </>
        )}
      </Show>
      <Show when={waiting().length > 0}>
        <section class="needs" aria-labelledby="needs-title">
          <h2 id="needs-title" class="needs-title">
            <Toned tone="attention">
              <Icon name="alert" />
              Needs you
            </Toned>
          </h2>
          <ul class="needs-list">
            <For each={waiting()} keyed={(member: Member) => keyText(member.key)}>
              {(member) => <NeedsRow member={member()} />}
            </For>
          </ul>
        </section>
      </Show>
      <Show
        when={rest().length > 0}
        fallback={
          <Show when={list().length === 0}>
            <p class="empty">
              {setup() === null
                ? "Add accounts in Manager on your Mac."
                : "This setup has no accounts."}
            </p>
          </Show>
        }
      >
        <ul class="cards">
          <For each={rest()} keyed={(member: Member) => keyText(member.key)}>
            {(member) => (
              <li>
                <Card member={member()} />
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

function ScopePills(props: { scope: Scope; onNewSetup: () => void }) {
  const remote = useRemote();
  const current = (id: SetupId | null) => {
    const scope = props.scope;
    const on = id === null ? scope.kind === "all" : scope.kind === "setup" && scope.id === id;
    return on ? "page" : undefined;
  };
  return (
    <nav class="scope-pills" aria-label="Scope">
      <a
        class="pill"
        href={hashOf({ kind: "overview", scope: { kind: "all" } })}
        aria-current={current(null)}
      >
        All accounts
      </a>
      <For each={remote.fleet().setups} keyed={(setup: Setup) => setup.id}>
        {(setup) => (
          <a
            class="pill"
            ref={recoverFocus()}
            href={hashOf({ kind: "overview", scope: { kind: "setup", id: setup().id } })}
            aria-current={current(setup().id)}
          >
            {setup().name}
          </a>
        )}
      </For>
      <Button class="pill" onClick={() => props.onNewSetup()}>
        <Icon name="plus" />
        New setup
      </Button>
    </nav>
  );
}

function ordersFor(members: readonly Member[], fleet: Fleet, action: Simple) {
  return members.flatMap((member) => {
    const order = simpleOrder(member, fleet, action);
    return order === null ? [] : [{ name: member.name, order }];
  });
}

function FleetActions(props: {
  list: readonly Member[];
  onRun: () => void;
  onNewSetup: () => void;
}) {
  const remote = useRemote();
  const [stopping, setStopping] = createSignal<Confirmation | null>(null);
  const closed = () => props.list.filter((member) => can(member.row, "launch"));
  const running = () => props.list.filter((member) => can(member.row, "stop"));
  const launch = () =>
    Promise.all(
      ordersFor(closed(), remote.fleet(), "launch").map(({ order }) => remote.act(order)),
    );
  const confirmStop = () => {
    const fleet = remote.fleet();
    const targets = ordersFor(running(), fleet, "stop");
    const one = targets.length === 1;
    setStopping({
      instance: fleet.instance,
      orders: targets.map(({ order }) => order),
      title: `Stop ${count(targets.length, "script", "scripts")}?`,
      body: `${names(targets.map(({ name }) => name))} ${one ? "stays" : "stay"} logged in.`,
      confirm: one ? "Stop script" : "Stop scripts",
    });
  };
  return (
    <div class="actions">
      <Act variant="ghost" class="new-setup" offline onPress={props.onNewSetup}>
        <Icon name="plus" />
        New setup
      </Act>
      <Act onPress={launch} reason={closed().length === 0 ? "Every account is open" : null}>
        Launch all
      </Act>
      <Act onPress={confirmStop} reason={running().length === 0 ? "Nothing is running" : null}>
        Stop running
      </Act>
      <Act variant="primary" onPress={props.onRun}>
        Run…
      </Act>
      <ConfirmOrders confirmation={stopping()} onClose={() => setStopping(null)} />
    </div>
  );
}

type Conflict = {
  setup: Pick<Setup, "id" | "name">;
  instance: Instance;
  names: readonly string[];
  confirm: string;
};

type Choice = NonNullable<StartConflicts["conflicts"]>;

function startBlocked(setup: Setup): string | null {
  if (setup.steps.length === 0) return "Add a script to this setup first";
  return setup.members.length === 0 ? "Add at least one account to this setup first" : null;
}

function SetupActions(props: { setup: Setup; onEdit: () => void }) {
  const remote = useRemote();
  const id = createMemo(() => props.setup.id);
  const [stopping, setStopping] = createSignal<Confirmation | null>(null);
  const [conflict, setConflict] = createSignal<Conflict | null>(() => {
    id();
    return null;
  });
  let shown = true;
  onCleanup(() => {
    shown = false;
  });
  const start = async (
    { setup, instance }: Pick<Conflict, "setup" | "instance">,
    conflicts: StartConflicts,
  ): Promise<Conflict | null> => {
    const sent = await remote.send(
      { type: "start_setup", setupId: setup.id, name: setup.name, ...conflicts },
      instance,
    );
    if (
      sent.kind === "refused" &&
      sent.status === 409 &&
      sent.names.length > 0 &&
      sent.confirm !== null &&
      shown &&
      id() === setup.id
    ) {
      return { setup, instance, names: sent.names, confirm: sent.confirm };
    }
    remote.report(sent);
    return null;
  };
  const begin = async (conflicts: StartConflicts) => {
    const found = await start({ setup: props.setup, instance: remote.fleet().instance }, conflicts);
    if (found !== null) setConflict(found);
  };
  const resolve = async (conflicts: Choice) => {
    const asked = conflict();
    if (asked === null) return;
    const { confirm } = asked;
    setConflict(
      await start(asked, conflicts === "replace" ? { conflicts, confirm } : { conflicts }),
    );
  };
  const confirmStop = () => {
    const { id, name } = props.setup;
    setStopping({
      instance: remote.fleet().instance,
      orders: [{ type: "stop_setup", setupId: id, name }],
      title: `Stop ${name}?`,
      body: "This stops running and queued scripts on this setup's accounts. The accounts stay logged in.",
      confirm: "Stop setup",
    });
  };
  const reason = () => startBlocked(props.setup);
  return (
    <div class="actions">
      <Act variant="ghost" onPress={props.onEdit}>
        Edit setup
      </Act>
      <Show when={props.setup.stoppable}>
        <Act onPress={confirmStop}>Stop</Act>
      </Show>
      <Act onPress={() => begin({ conflicts: "enqueue" })} reason={reason()}>
        Add to queue
      </Act>
      <Act variant="primary" onPress={() => begin({})} reason={reason()}>
        Start
      </Act>
      <ConfirmOrders confirmation={stopping()} onClose={() => setStopping(null)} />
      <ConflictDialog conflict={conflict()} onClose={() => setConflict(null)} onResolve={resolve} />
    </div>
  );
}

function ConflictDialog(props: {
  conflict: Conflict | null;
  onClose: () => void;
  onResolve: (choice: Choice) => Promise<void>;
}) {
  let content: HTMLElement | undefined;
  createEffect(
    () => props.conflict,
    (now, before) => {
      if (now !== null && before) content?.focus();
    },
  );
  const busy = () => props.conflict?.names ?? [];
  const one = () => busy().length === 1;
  return (
    <Question
      class="choices"
      ref={(element) => {
        content = element;
      }}
      open={props.conflict !== null}
      onOpenChange={(open, details) => {
        if (details.reason === "action") details.cancel();
        else if (!open) props.onClose();
      }}
      title={`Start ${props.conflict?.setup.name ?? ""}?`}
      body={
        one()
          ? `${names(busy())} is busy. Replace stops it and clears its waiting queue.`
          : `${names(busy())} are busy. Replace stops them and clears their waiting queues.`
      }
    >
      <Answer variant="secondary" onPress={() => props.onResolve("skip")}>
        Skip busy
      </Answer>
      <Answer variant="secondary" onPress={() => props.onResolve("enqueue")}>
        Add to queue
      </Answer>
      <Answer variant="primary" onPress={() => props.onResolve("replace")}>
        {one() ? "Replace script" : "Replace scripts"}
      </Answer>
    </Question>
  );
}

function Progress(props: { list: readonly Member[]; label: string }) {
  return (
    <div class="progress" role="img" aria-label={props.label}>
      <For each={props.list} keyed={(member: Member) => keyText(member.key)}>
        {(member) => (
          <span data-tone={statusTone[member().row.status]} data-status={member().row.status} />
        )}
      </For>
    </div>
  );
}

type Draft = { kind: "daily" | "reset"; at: string; days: readonly Day[] };

function draftOf(setup: Setup): Draft {
  const trigger = setup.planned?.trigger;
  if (trigger === undefined) return { kind: "reset", at: "", days: DAYS };
  return trigger.kind === "daily"
    ? { kind: "daily", at: trigger.at.slice(0, 5), days: trigger.days }
    : { kind: "reset", at: "", days: trigger.days };
}

type ScheduleTarget = { setupId: SetupId; instance: Instance; accountsRevision: number };

function Schedule(props: { setup: Setup }) {
  const remote = useRemote();
  const setupId = createMemo(() => props.setup.id);
  const instance = createMemo(() => remote.fleet().instance);
  const [target, setTarget] = createSignal<ScheduleTarget | null>(() => {
    setupId();
    instance();
    return null;
  });
  const [draft, setDraft] = createSignal<Draft>(draftOf(props.setup));
  const [error, setError] = createSignal<string | null>(null);
  const planned = () => props.setup.planned;
  const next = () => {
    const current = planned();
    return current === null ? null : nextRun(current, remote.now());
  };
  const last = () => {
    const current = planned();
    return current === null ? null : lastRun(current, remote.now());
  };
  const reason = () => {
    const current = draft();
    if (current.days.length === 0) return "Choose at least one day";
    if (current.kind === "daily" && !/^([01]\d|2[0-3]):[0-5]\d$/.test(current.at)) {
      return "Enter a start time";
    }
    return null;
  };
  const open = () => {
    setDraft(draftOf(props.setup));
    setError(null);
    setTarget({
      setupId: setupId(),
      instance: instance(),
      accountsRevision: remote.fleet().accountsRevision,
    });
  };
  const change = async (
    order: { type: "set_schedule"; trigger: Trigger } | { type: "clear_schedule" },
  ) => {
    const opened = target();
    if (opened === null) return;
    const { setupId, instance, accountsRevision } = opened;
    const sent = await remote.send({ ...order, setupId, accountsRevision }, instance);
    if (target() !== opened) return;
    setError(problem(sent));
    if (sent.kind === "ok") setTarget(null);
  };
  const save = () => {
    const { kind, at, days } = draft();
    return change({
      type: "set_schedule",
      trigger: kind === "daily" ? { kind, at: `${at}:00`, days } : { kind, days },
    });
  };
  const clear = () => change({ type: "clear_schedule" });
  return (
    <Popover
      open={target() !== null}
      onOpenChange={(next) => {
        if (next) open();
        else setTarget(null);
      }}
    >
      <PopoverTrigger class="schedule-trigger" ref={recoverFocus()}>
        <Icon name="clock" />
        <span class="tnum">
          {(() => {
            const current = planned();
            return current === null ? "Add schedule" : scheduleText(current.trigger);
          })()}
        </span>
        <Show when={next()}>
          {(line) => (
            <Toned tone={line().tone} class="tnum">
              {line().text}
            </Toned>
          )}
        </Show>
        <Icon name="down" class="small" />
      </PopoverTrigger>
      <PopoverContent
        class="popover schedule"
        side="bottom"
        align="start"
        sideOffset={4}
        aria-label="Schedule"
      >
        <form onSubmit={(event) => event.preventDefault()}>
          <div class="popover-body">
            <div class="field">
              <span class="field-label">Starts</span>
              <SegmentedControl
                class="segmented"
                value={draft().kind}
                onValueChange={(value) => {
                  if (value === "daily" || value === "reset") {
                    setDraft((current) => ({ ...current, kind: value }));
                  }
                }}
                aria-label="Starts"
              >
                <SegmentedControlItem value="reset">At daily reset</SegmentedControlItem>
                <SegmentedControlItem value="daily">At a time</SegmentedControlItem>
              </SegmentedControl>
              <Show when={draft().kind === "daily"}>
                <Input
                  class="input tnum"
                  type="time"
                  aria-label="Start time"
                  value={draft().at}
                  onValueChange={(at) => setDraft((current) => ({ ...current, at }))}
                />
              </Show>
            </div>
            <div class="field">
              <span class="field-label">Days</span>
              <ToggleGroup
                class="days"
                multiple
                aria-label="Days"
                value={[...draft().days]}
                onValueChange={(days) =>
                  setDraft((current) => ({
                    ...current,
                    days: DAYS.filter((day) => days.includes(day)),
                  }))
                }
              >
                <For each={DAYS}>
                  {(day) => (
                    <Toggle class="day" value={day}>
                      {day}
                    </Toggle>
                  )}
                </For>
              </ToggleGroup>
            </div>
            <Show when={last()}>
              {(line) => (
                <Toned tone={line().tone} class="note">
                  {line().text}
                </Toned>
              )}
            </Show>
            <Show when={error()}>
              {(text) => (
                <p class="error" role="alert">
                  {text()}
                </p>
              )}
            </Show>
          </div>
          <div class="popover-foot">
            <Show when={planned() !== null}>
              <Act variant="ghost" class="danger-text" onPress={clear}>
                Remove schedule
              </Act>
            </Show>
            <span class="grow" />
            <Button class="btn" data-variant="ghost" onClick={() => setTarget(null)}>
              Cancel
            </Button>
            <Act variant="primary" submit onPress={save} reason={reason()}>
              Save
            </Act>
          </div>
        </form>
      </PopoverContent>
    </Popover>
  );
}

const sameAccount = (gone: HTMLElement) =>
  document.querySelector<HTMLElement>(`.overview [href="${gone.getAttribute("href")}"]`);

function NeedsRow(props: { member: Member }) {
  const context = () => {
    const blocker = props.member.row.blocker;
    if (blocker?.kind === "dialog") return blocker.request.message;
    return props.member.row.script?.name ?? place(props.member.row);
  };
  const label = () => props.member.row.blocker?.label ?? props.member.row.statusLabel;
  return (
    <li class="needs-row">
      <a
        class="needs-open"
        ref={recoverFocus(sameAccount)}
        href={hashOf({ kind: "member", key: props.member.key })}
      >
        <strong class="needs-name">{props.member.name}</strong>
        <Toned tone={statusTone[props.member.row.status]} class="needs-label">
          {label()}
        </Toned>
        <Show when={context()}>{(text) => <span class="needs-context muted">{text()}</span>}</Show>
      </a>
      <QuickFix member={props.member} />
    </li>
  );
}

function Card(props: { member: Member }) {
  const remote = useRemote();
  const row = () => props.member.row;
  const script = () => {
    const name = row().script?.name;
    if (name === null || name === undefined) return null;
    const time = scriptTime(row(), remote.now());
    const waiting = row().queue.waiting.length;
    return [name, time, waiting > 0 ? `${waiting} queued` : null]
      .filter((part) => part !== null)
      .join(" · ");
  };
  return (
    <a
      class="card"
      ref={recoverFocus(sameAccount)}
      href={hashOf({ kind: "member", key: props.member.key })}
    >
      <span class="card-head">
        <strong>{props.member.name}</strong>
        <StatusWord row={row()} />
      </span>
      <Show when={place(row())}>{(text) => <span class="line">{text()}</span>}</Show>
      <Show when={character(row())}>{(text) => <span class="line muted">{text()}</span>}</Show>
      <Show when={script()}>{(text) => <span class="line tnum">{text()}</span>}</Show>
      <Show when={row().script?.activity}>
        {(text) => <span class="line muted">{text()}</span>}
      </Show>
    </a>
  );
}
