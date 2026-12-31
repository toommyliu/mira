import { Button } from "@ui-sdk/solid/button";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import { Popover, PopoverContent, PopoverTrigger } from "@ui-sdk/solid/popover";
import { TimeInput } from "@ui-sdk/solid/time-input";
import { Toggle, ToggleGroup } from "@ui-sdk/solid/toggle";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/solid/tooltip";
import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";

import type { Day, Instance, Row, Setup, SetupId, Status, Trigger } from "./api.ts";
import { QuickFix } from "./blocker.tsx";
import { type Ask, BulkAsk, BulkBar, PickTools } from "./bulk-bar.tsx";
import type { Sent, StartConflicts } from "./commands.ts";
import { createDragPick } from "./drag-pick.ts";
import {
  DAYS,
  HOUR_CYCLE,
  count,
  knownZone,
  lastRun,
  names,
  needYou,
  nextRun,
  refreshTime,
  scheduleText,
  serverMidnight,
} from "./facts.ts";
import { type Member, type Scope, blocked, can, inScope, keyText, setupOf } from "./fleet.ts";
import { keepFocusInOrder, recoverFocus } from "./focus.ts";
import { usePhone } from "./phone.ts";
import type { RunRequest } from "./run.tsx";
import { Scroller } from "./scroller.tsx";
import { SchedulesPaused } from "./setups.tsx";
import { TabRowLink } from "./tab-row.tsx";
import { type Keys, eligible, firstPicks, keysOf, mark, tick } from "./targets.ts";
import {
  Act,
  Answer,
  type Confirmation,
  ConfirmOrders,
  Icon,
  PaneTop,
  Question,
  Toned,
  flag,
  lastShown,
  problem,
  useRemote,
} from "./ui.tsx";

const COUNTS: readonly { of: Status; text: (n: number) => string }[] = [
  { of: "needsYou", text: needYou },
  { of: "starting", text: (n) => `${n} starting` },
  { of: "running", text: (n) => `${n} running` },
  { of: "idle", text: (n) => `${n} idle` },
  { of: "done", text: (n) => `${n} done` },
  { of: "offline", text: (n) => `${n} offline` },
];

const NONE: Keys = new Set();

function summary(list: readonly Member[]): { of: Status; text: string }[] {
  return COUNTS.flatMap(({ of, text }) => {
    const n = list.filter((member) => member.row.status === of).length;
    return n === 0 ? [] : [{ of, text: text(n) }];
  });
}

export function Overview(props: {
  scope: Scope;
  filter: Status | null;
  onFilter: (filter: Status | null) => void;
  onBack: () => void;
  onRun: (request: RunRequest) => void;
  onEditSetup: (id: SetupId) => void;
}) {
  const remote = useRemote();
  const phone = usePhone();
  const list = createMemo(() => inScope(remote.members(), remote.fleet(), props.scope));
  const scopeKey = createMemo(() => (props.scope.kind === "setup" ? props.scope.id : null));
  const rows = createMemo(() => {
    const waiting = list().filter((member) => blocked(member.row));
    const rest = list().filter((member) => !blocked(member.row));
    return [...waiting, ...rest].filter(
      (member) => props.filter === null || member.row.status === props.filter,
    );
  });
  keepFocusInOrder(".accounts", () => rows().map((member) => keyText(member.key)));
  const fixable = (row: Row) => blocked(row) && (phone() || props.filter === "needsYou");
  const setup = () => {
    const scope = props.scope;
    return scope.kind === "setup" ? setupOf(remote.fleet(), scope.id) : null;
  };
  const schedulable = () => {
    const current = setup();
    if (current === null) return null;
    return current.planned !== null || startBlocked(current) === null ? current : null;
  };
  const fillable = () =>
    remote.members().some(({ key }) => key.kind === "account") ? setup() : null;
  const parts = createMemo(() => summary(list()));
  const order = () => rows().map(({ key }) => keyText(key));
  const instance = createMemo(() => remote.fleet().instance);
  const [ticked, setTicked] = createSignal((): Keys => {
    scopeKey();
    instance();
    return NONE;
  });
  const picked = createMemo(() => rows().filter(({ key }) => ticked().has(keyText(key))));
  const picking = {
    get picked() {
      return picked();
    },
    get shown() {
      return rows().length;
    },
    onAll: () => setTicked(keysOf(rows())),
    onClear: () => setTicked(NONE),
  };
  const choosing = () => !phone() && picked().length > 0;
  const [ask, setAsk] = createSignal((): Ask | null => {
    instance();
    return null;
  });
  const stoppable = createMemo(() => rows().filter(({ row }) => can(row, "stop")));
  let last: string | null = null;
  const pick = (member: Member, on: boolean, range: boolean) => {
    const key = keyText(member.key);
    const from = range ? last : null;
    last = key;
    setTicked((before) => tick(order(), before, { key, on, from }));
  };
  const drag = createDragPick({
    row: ".accounts > li",
    view: ".pane",
    order,
    picked: ticked,
    onPick: (keys, from) => {
      last = from;
      setTicked(keys);
    },
  });
  const settle = (picks: Keys, failed: Keys) => {
    const sent = [...picks].filter((key) => !failed.has(key));
    setTicked((before) => mark(before, sent, false));
  };
  const run = () => {
    const able = picked().filter(eligible);
    props.onRun({
      kind: "scope",
      scope: props.scope,
      picks: able.length > 0 ? keysOf(able) : firstPicks(list().filter(eligible), keysOf(rows())),
    });
  };
  const stopAll = () => {
    const members = stoppable();
    setAsk({ action: "stop", members, picks: keysOf(members) });
  };
  createEffect(
    () => props.filter !== null && !parts().some(({ of }) => of === props.filter),
    (emptied) => {
      if (emptied) props.onFilter(null);
    },
  );
  return (
    <section class="overview" aria-labelledby="pane-title" ref={recoverFocus()}>
      <PaneTop
        lead={
          <Show
            when={setup() !== null}
            fallback={
              <h1 id="pane-title" tabindex={-1}>
                {phone() ? "Accounts" : "Overview"}
              </h1>
            }
          >
            <Button class="crumb" ref={recoverFocus()} onClick={() => props.onBack()}>
              <Icon name="back" />
              <span>{phone() ? "Setups" : "Overview"}</span>
            </Button>
          </Show>
        }
      >
        <header class="pane-head">
          <div class="pane-title">
            <Show when={setup()}>
              {(current) => (
                <h1 id="pane-title" tabindex={-1}>
                  {current().name}
                </h1>
              )}
            </Show>
            <Show when={setup()?.summary}>
              {(scripts) => <p class="scripts muted">{scripts()}</p>}
            </Show>
            <ToggleGroup
              class="summary"
              aria-label="Filter by status"
              value={props.filter === null ? [] : [props.filter]}
              onValueChange={([picked]) =>
                props.onFilter(COUNTS.find(({ of }) => of === picked)?.of ?? null)
              }
            >
              <For each={parts()} keyed={({ of }) => of}>
                {(part, at) => (
                  <span class="part">
                    <Show when={at() > 0}>
                      <span class="sep" aria-hidden="true">
                        ·
                      </span>
                    </Show>
                    <Toggle
                      class="filter"
                      value={part().of}
                      data-status={part().of}
                      ref={recoverFocus()}
                    >
                      {part().text}
                    </Toggle>
                  </span>
                )}
              </For>
            </ToggleGroup>
          </div>
          <div class="head-actions" data-picking={choosing() ? "" : undefined}>
            <Show
              when={setup()}
              fallback={
                <div class="actions">
                  <Show when={stoppable().length > 0}>
                    <Act onPress={stopAll}>Stop all</Act>
                  </Show>
                  <Act variant="primary" onPress={run} opensScripts>
                    Run…
                  </Act>
                </div>
              }
            >
              {(current) => (
                <SetupActions setup={current()} onEdit={() => props.onEditSetup(current().id)} />
              )}
            </Show>
            <Show when={choosing()}>
              <div class="actions">
                <PickTools {...picking} variant="secondary" />
              </div>
            </Show>
          </div>
        </header>
      </PaneTop>
      <SchedulesPaused scope={props.scope} />
      <Show when={schedulable()}>{(current) => <Schedule setup={current()} />}</Show>
      <Show
        when={list().length > 0}
        fallback={
          <Show
            when={fillable()}
            fallback={<p class="empty">Add accounts in Manager on your Mac.</p>}
          >
            {(current) => (
              <EmptySetup setup={current()} onEdit={() => props.onEditSetup(current().id)} />
            )}
          </Show>
        }
      >
        <ul
          class="accounts"
          onPointerDown={(event) => {
            if (event.target.closest(".quick-fix") === null) drag(event);
          }}
        >
          <For each={rows()} keyed={(member: Member) => keyText(member.key)}>
            {(member) => (
              <li
                onClick={(event) => {
                  if (picked().length === 0 || !pointsAtRow(event)) return;
                  event.preventDefault();
                  pick(member(), !ticked().has(keyText(member().key)), event.shiftKey);
                }}
              >
                <PickBox
                  name={member().name}
                  picked={ticked().has(keyText(member().key))}
                  onPick={(on, range) => pick(member(), on, range)}
                />
                <TabRowLink member={member()} />
                <Show when={fixable(member().row)}>
                  <QuickFix member={member()} choices={phone() ? 3 : 2} />
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <BulkBar {...picking} onRun={run} onAsk={setAsk} onSent={settle} />
      <BulkAsk ask={ask()} onClose={() => setAsk(null)} onSent={settle} />
    </section>
  );
}

const pointsAtRow = (event: MouseEvent) =>
  event.detail > 0 &&
  !event.metaKey &&
  !event.ctrlKey &&
  event.target instanceof Element &&
  event.target.closest(".tab-row") !== null;

function PickBox(props: {
  name: string;
  picked: boolean;
  onPick: (on: boolean, range: boolean) => void;
}) {
  let range = false;
  return (
    <label
      class="pick"
      onPointerDown={(event) => {
        range = event.shiftKey;
      }}
    >
      <Checkbox
        class="checkbox"
        aria-label={`Select ${props.name}`}
        checked={props.picked}
        onCheckedChange={(on) => {
          props.onPick(on === true, range);
          range = false;
        }}
      >
        <CheckboxIndicator class="checkbox-mark">
          <Icon name="check" />
        </CheckboxIndicator>
      </Checkbox>
    </label>
  );
}

type Conflict = {
  setup: Pick<Setup, "id" | "name">;
  instance: Instance;
  names: readonly string[];
  confirm: string;
};

type Choice = "skip" | "replace";

function startBlocked(setup: Setup): string | null {
  if (setup.steps.length === 0) return "Add a script to this setup first";
  return setup.members.length === 0 ? "Add at least one account to this setup first" : null;
}

function EmptySetup(props: { setup: Setup; onEdit: () => void }) {
  const scriptless = () => props.setup.steps.length === 0;
  return (
    <div class="setup-empty">
      <p>
        {scriptless() ? "This setup has no scripts or accounts." : "This setup has no accounts."}
      </p>
      <Act variant="primary" onPress={props.onEdit}>
        {scriptless() ? "Add scripts and accounts" : "Add accounts"}
      </Act>
    </div>
  );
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
  const savedName = (setup: Pick<Setup, "id" | "name">) =>
    setupOf(remote.unredacted(), setup.id)?.name ?? setup.name;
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
  const begin = async () => {
    const found = await start(
      {
        setup: { id: props.setup.id, name: savedName(props.setup) },
        instance: remote.fleet().instance,
      },
      {},
    );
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
      orders: [{ type: "stop_setup", setupId: id, name: savedName(props.setup) }],
      title: `Stop ${name}?`,
      body: "Running scripts stop and queues pause. Pending logins for those scripts are canceled.",
      confirm: "Stop setup",
    });
  };
  return (
    <div class="actions">
      <Act variant="ghost" class="setup-edit" onPress={props.onEdit}>
        <Icon name="edit" />
        Edit
      </Act>
      <Show when={props.setup.stoppable}>
        <Act onPress={confirmStop}>Stop</Act>
      </Show>
      <Act variant="primary" onPress={begin} reason={startBlocked(props.setup)}>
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
  const remote = useRemote();
  const shown = lastShown(() => props.conflict);
  const busy = () => shown()?.names ?? [];
  const one = () => busy().length === 1;
  const who = () =>
    remote.redacting() ? count(busy().length, "account", "accounts") : names(busy());
  const others = () => {
    const conflict = shown();
    const members = conflict === null ? [] : setupOf(remote.fleet(), conflict.setup.id)?.members;
    return (members?.length ?? 0) > busy().length;
  };
  const setupName = () => {
    const current = shown()?.setup;
    if (current === undefined) return "";
    return (
      setupOf(remote.fleet(), current.id)?.name ?? (remote.redacting() ? "Setup" : current.name)
    );
  };
  return (
    <Question
      ref={(element) => {
        content = element;
      }}
      open={props.conflict !== null}
      onOpenChange={(open, details) => {
        if (details.reason === "action") details.cancel();
        else if (!open) props.onClose();
      }}
      title={`Start ${setupName()}?`}
      body={
        one()
          ? `${who()} is busy. Replace stops it and clears its waiting queue.`
          : `${who()} are busy. Replace stops them and clears their waiting queues.`
      }
    >
      <Show when={others()}>
        <Answer variant="secondary" onPress={() => props.onResolve("skip")}>
          Skip busy
        </Answer>
      </Show>
      <Answer variant="primary" onPress={() => props.onResolve("replace")}>
        {one() ? "Replace script" : "Replace scripts"}
      </Answer>
    </Question>
  );
}

type Form = { days: readonly Day[]; at: string | null; restartInterrupted: boolean };

type ScheduleTarget = {
  setupId: SetupId;
  instance: Instance;
  accountsRevision: number;
};

function Schedule(props: { setup: Setup }) {
  const remote = useRemote();
  const setupId = createMemo(() => props.setup.id);
  const instance = createMemo(() => remote.fleet().instance);
  const refresh = createMemo(() => remote.fleet().clock.refresh);
  const zone = createMemo(() => knownZone(remote.fleet().clock.zone));
  const [target, setTarget] = createSignal<ScheduleTarget | null>(() => {
    setupId();
    instance();
    return null;
  });
  const [form, setForm] = createSignal<Form>({ days: DAYS, at: null, restartInterrupted: false });
  const [error, setError] = createSignal<Sent | null>(null);
  const overlap = () => {
    const current = error();
    return current?.kind === "refused" && current.overlap === true;
  };
  const shownError = () => {
    const current = error();
    if (current === null) return null;
    if (overlap() && remote.redacting()) {
      return "Another setup with one of these accounts is scheduled to start at the same time.";
    }
    return problem(current);
  };
  const planned = () => props.setup.planned;
  const next = () => {
    const current = planned();
    return current === null ? null : nextRun(current, remote.now(), zone());
  };
  const last = () => {
    const current = planned();
    return current === null ? null : lastRun(current, remote.now(), zone());
  };
  const removing = () => form().days.length === 0 && planned() !== null;
  const reason = () => {
    if (removing()) return null;
    if (form().days.length === 0) return "Choose at least one day";
    return form().at === null ? "Enter a start time" : null;
  };
  const edit = (change: Partial<Form>) => {
    setError(null);
    setForm((current) => ({ ...current, ...change }));
  };
  const open = () => {
    const trigger = planned()?.trigger;
    setForm({
      days: trigger?.days ?? DAYS,
      at: trigger?.at ?? remote.fleet().clock.defaultStart,
      restartInterrupted: trigger?.restartInterrupted ?? false,
    });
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
    setError(sent);
    if (sent.kind === "ok") setTarget(null);
  };
  const save = () => {
    const { days, at, restartInterrupted } = form();
    if (at === null) return;
    return change({
      type: "set_schedule",
      trigger: restartInterrupted ? { at, days, restartInterrupted } : { at, days },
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
      <PopoverTrigger class="schedule-trigger tnum" ref={recoverFocus()}>
        <Icon name="clock" />
        <Show when={planned()} fallback="Add schedule">
          {(current) => <span class="schedule-when">{scheduleText(current().trigger)}</span>}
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
          <Scroller class="popover-body">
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
              <span class="field-label">Starts at</span>
              <Tooltip toggleable>
                <TooltipTrigger
                  class="btn icon refresh-info"
                  data-variant="ghost"
                  aria-label="Daily refresh time"
                >
                  <Icon name="info" />
                </TooltipTrigger>
                <TooltipContent class="tip" side="top" align="start">
                  Dailies refresh at {refreshTime(refresh(), remote.now(), zone())}
                  <Show when={refresh() !== "00:00"}>
                    <div class="muted">{serverMidnight(remote.now())}</div>
                  </Show>
                </TooltipContent>
              </Tooltip>
              <TimeInput
                class="input start-time"
                aria-label="Starts at"
                aria-invalid={flag(overlap())}
                hourCycle={HOUR_CYCLE}
                value={form().at?.slice(0, 5) ?? null}
                onValueChange={(start) => edit({ at: start === null ? null : `${start}:00` })}
              />
            </div>
            <label class="check">
              <Checkbox
                class="checkbox"
                checked={form().restartInterrupted}
                onCheckedChange={(on) => edit({ restartInterrupted: on === true })}
              >
                <CheckboxIndicator class="checkbox-mark">
                  <Icon name="check" />
                </CheckboxIndicator>
              </Checkbox>
              <span>Restart interrupted scripts afterward</span>
            </label>
            <Show when={last()}>{(line) => <Toned tone={line().tone}>{line().text}</Toned>}</Show>
            <Show when={reason()}>
              {(text) => (
                <p class="error" id="schedule-reason" role="status">
                  {text()}
                </p>
              )}
            </Show>
            <Show when={shownError()}>
              {(text) => (
                <p class="error" role="alert">
                  {text()}
                </p>
              )}
            </Show>
          </Scroller>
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
