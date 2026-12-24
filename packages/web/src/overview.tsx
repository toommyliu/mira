import { Button } from "@ui-sdk/solid/button";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@ui-sdk/solid/popover";
import { TimeInput } from "@ui-sdk/solid/time-input";
import { Toggle, ToggleGroup } from "@ui-sdk/solid/toggle";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";

import type { Day, Instance, Row, Setup, SetupId, Status, Trigger } from "./api.ts";
import { QuickFix } from "./blocker.tsx";
import type { StartConflicts } from "./commands.ts";
import {
  DAYS,
  HOUR_CYCLE,
  type Start,
  type Tone,
  character,
  count,
  knownZone,
  lastRun,
  names,
  needYou,
  nextRun,
  place,
  refreshTime,
  scheduleText,
  scriptTime,
  serverMidnight,
  startOf,
} from "./facts.ts";
import {
  type Member,
  type Scope,
  blocked,
  can,
  inScope,
  keyText,
  ordersFor,
  setupOf,
} from "./fleet.ts";
import { keepFocusInOrder, recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import { hashOf } from "./route.ts";
import type { RunRequest } from "./run.tsx";
import { ScopePills } from "./setups.tsx";
import { TabRowLink } from "./tab-row.tsx";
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

type Bucket = Status | "done" | "notOpen";

function bucketOf(row: Row): Bucket {
  if (row.status === null) return "notOpen";
  return row.status === "idle" && row.script?.phase === "finished" ? "done" : row.status;
}

const BUCKETS: readonly { of: Bucket; tone: Tone; text: (n: number) => string }[] = [
  { of: "working", tone: "default", text: (n) => `${n} working` },
  { of: "needsYou", tone: "attention", text: needYou },
  { of: "idle", tone: "muted", text: (n) => `${n} idle` },
  { of: "done", tone: "muted", text: (n) => `${n} done` },
  { of: "notOpen", tone: "muted", text: (n) => `${n} not open` },
];

function summary(list: readonly Member[]): { text: string; tone: Tone }[] {
  return BUCKETS.flatMap((bucket) => {
    const n = list.filter((member) => bucketOf(member.row) === bucket.of).length;
    return n === 0 ? [] : [{ text: bucket.text(n), tone: bucket.tone }];
  });
}

export function Overview(props: {
  scope: Scope;
  onBack: () => void;
  onRun: (request: RunRequest) => void;
  onEditSetup: (id: SetupId | null) => void;
}) {
  const remote = useRemote();
  const phone = usePhone();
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
      <Show when={phone() && setup() !== null}>
        <Button class="crumb" onClick={() => props.onBack()}>
          <Icon name="back" />
          <span>Setups</span>
        </Button>
      </Show>
      <Show when={!phone()}>
        <ScopePills scope={props.scope} onNewSetup={() => props.onEditSetup(null)} />
      </Show>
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
            />
          }
        >
          {(current) => (
            <SetupActions setup={current()} onEdit={() => props.onEditSetup(current().id)} />
          )}
        </Show>
      </header>
      <Show when={setup()}>{(current) => <Schedule setup={current()} />}</Show>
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
                <Show when={phone()} fallback={<Card member={member()} />}>
                  <TabRowLink member={member()} next={sameAccount} />
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

function FleetActions(props: { list: readonly Member[]; onRun: () => void }) {
  const remote = useRemote();
  const [stopping, setStopping] = createSignal<Confirmation | null>(null);
  const launch = () =>
    Promise.all(
      ordersFor(props.list, remote.fleet(), "launch").map(({ order }) => remote.act(order)),
    );
  const confirmStop = () => {
    const targets = ordersFor(props.list, remote.fleet(), "stop");
    const one = targets.length === 1;
    setStopping({
      instance: remote.fleet().instance,
      orders: targets.map(({ order }) => order),
      title: `Stop ${count(targets.length, "script", "scripts")}?`,
      body: `${names(targets.map(({ name }) => name))} ${one ? "stays" : "stay"} logged in.`,
      confirm: one ? "Stop script" : "Stop scripts",
    });
  };
  return (
    <div class="actions">
      <Act onPress={launch} disabled={!props.list.some(({ row }) => can(row, "launch"))}>
        Launch all
      </Act>
      <Act onPress={confirmStop} disabled={!props.list.some(({ row }) => can(row, "stop"))}>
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

type Form = { days: readonly Day[]; start: Start | null };

function formOf(setup: Setup): Form {
  const { days, ...start } = setup.planned?.trigger ?? { kind: "reset", days: DAYS };
  return { days, start };
}

type ScheduleTarget = {
  setupId: SetupId;
  instance: Instance;
  accountsRevision: number;
};

function Schedule(props: { setup: Setup }) {
  const remote = useRemote();
  const setupId = createMemo(() => props.setup.id);
  const instance = createMemo(() => remote.fleet().instance);
  const reset = createMemo(() => remote.fleet().clock.reset);
  const zone = createMemo(() => knownZone(remote.fleet().clock.zone));
  const [target, setTarget] = createSignal<ScheduleTarget | null>(() => {
    setupId();
    instance();
    return null;
  });
  const [form, setForm] = createSignal<Form>({ days: DAYS, start: null });
  const [error, setError] = createSignal<string | null>(null);
  const planned = () => props.setup.planned;
  const next = () => {
    const current = planned();
    return current === null ? null : nextRun(current, remote.now(), zone());
  };
  const last = () => {
    const current = planned();
    return current === null ? null : lastRun(current, remote.now(), zone());
  };
  const at = () => {
    const { start } = form();
    return start === null ? null : startOf(start, reset());
  };
  const refresh = () => refreshTime(reset(), remote.now(), zone());
  const removing = () => form().days.length === 0 && planned() !== null;
  const reason = () => {
    if (removing()) return null;
    if (form().days.length === 0) return "Choose at least one day";
    return form().start === null ? "Enter a start time" : null;
  };
  const edit = (change: Partial<Form>) => {
    setError(null);
    setForm((current) => ({ ...current, ...change }));
  };
  const editStart = (at: string | null) => {
    if (at === null) edit({ start: null });
    else edit({ start: at === reset() ? { kind: "reset" } : { kind: "daily", at: `${at}:00` } });
  };
  const open = () => {
    setForm(formOf(props.setup));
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
    const { days, start } = form();
    return start === null
      ? undefined
      : change({ type: "set_schedule", trigger: { ...start, days } });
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
      <PopoverTrigger class="schedule-trigger tnum" ref={recoverFocus()}>
        <Icon name="clock" />
        <Show when={planned()} fallback="Add schedule">
          {(current) => (
            <span class="schedule-when">{scheduleText(current().trigger, reset())}</span>
          )}
        </Show>
        <Show when={next()}>
          {(line) => (
            <>
              <span aria-hidden="true">·</span>
              <Toned tone={line().tone}>{line().text}</Toned>
            </>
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
        <form novalidate onSubmit={(event) => event.preventDefault()}>
          <div class="popover-body">
            <div class="field">
              <span class="field-label">Days</span>
              <div class="days">
                <ToggleGroup
                  class="days-group"
                  multiple
                  aria-label="Days"
                  value={[...form().days]}
                  onValueChange={(days) => edit({ days: DAYS.filter((day) => days.includes(day)) })}
                >
                  <For each={DAYS}>
                    {(day) => (
                      <Toggle class="day" value={day}>
                        <Icon name="check" class="small" />
                        {day}
                      </Toggle>
                    )}
                  </For>
                </ToggleGroup>
                <Button
                  class="days-all"
                  aria-label={form().days.length === 0 ? "All days" : "Clear days"}
                  onClick={() => edit({ days: form().days.length === 0 ? DAYS : [] })}
                >
                  {form().days.length === 0 ? "All" : "Clear"}
                </Button>
              </div>
            </div>
            <div class="start">
              <div>
                <span class="field-label">Starts at</span>
                <Show when={planned() === null}>
                  <p class="refresh">
                    Dailies refresh at{" "}
                    <Show when={reset() !== "00:00"} fallback={refresh()}>
                      <Popover>
                        <PopoverTrigger class="reveal">{refresh()}</PopoverTrigger>
                        <PopoverContent
                          class="popover hint"
                          side="bottom"
                          align="end"
                          sideOffset={4}
                        >
                          <PopoverTitle>{serverMidnight(remote.now())}</PopoverTitle>
                        </PopoverContent>
                      </Popover>
                    </Show>
                  </p>
                </Show>
              </div>
              <TimeInput
                class="input start-time"
                aria-label="Starts at"
                hourCycle={HOUR_CYCLE}
                value={at()}
                onValueChange={editStart}
              />
            </div>
            <Show when={last()}>
              {(line) => (
                <Toned tone={line().tone} class="note">
                  {line().text}
                </Toned>
              )}
            </Show>
            <Show when={reason()}>
              {(text) => (
                <p class="error" id="schedule-reason" role="status">
                  {text()}
                </p>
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
            <span class="grow" />
            <Button class="btn" data-variant="ghost" onClick={() => setTarget(null)}>
              Cancel
            </Button>
            <Act
              variant={removing() ? "danger" : "primary"}
              submit={!removing()}
              onPress={() => (removing() ? clear() : save())}
              disabled={reason() !== null}
              describedBy="schedule-reason"
            >
              {removing() ? "Remove schedule" : "Save"}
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
        <Toned tone="attention" class="needs-label">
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
