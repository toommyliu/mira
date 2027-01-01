import { isDeepStrictEqual } from "node:util";

import {
  API,
  type RunEffect,
  type Action,
  type DialogRequest,
  type Fleet,
  type LogEvent,
  type LogLine,
  type Login,
  type Phase,
  type Trigger,
} from "../src/api.ts";
import type {
  AccountTarget,
  Order,
  RunInputs,
  Same,
  SetupDraft,
  TabTarget,
  Values,
} from "../src/commands.ts";
import { DAYS } from "../src/facts.ts";
import { initialValues } from "../src/values.ts";
import { inputs, library } from "./library.ts";

type Wire = typeof Fleet.Encoded;
type Row = Wire["tabs"][number];
type Status = Row["status"];
type Setup = Wire["setups"][number];
type LogSent = typeof LogEvent.Encoded;

type Job = { id: number; script: string; values: Values };
type Run = Job & { phase: Phase; since: number };
type Tab = {
  id: number;
  login: typeof Login.Type;
  server: string;
  run: Run | null;
  dialog: { id: number; request: DialogRequest } | null;
  queue: Job[];
  paused: boolean;
  setup: string | null;
  log: LogLine[];
};
type Account = {
  id: string;
  name: string;
  class: string;
  level: number;
  tab: Tab | null;
  last: Run | null;
};
type Plan = Pick<Setup, "id" | "name" | "launch"> & {
  planned: Setup["planned"];
  steps: { scriptId: string; presetId: string | null }[];
  members: string[];
};

export type Reply = { status: number; body?: unknown };

const OK: Reply = { status: 204 };
const refused = (error: string, more: object = {}): Reply => ({
  status: 409,
  body: { error, ...more },
});

const MINUTE = 60_000;
const KEPT_LINES = 500;

function scheduled(
  trigger: Trigger,
  last: NonNullable<Setup["planned"]>["last"],
): Setup["planned"] {
  const [hours = 0, minutes = 0] = trigger.at.split(":").map(Number);
  const at = new Date();
  at.setHours(hours, minutes, 0, 0);
  const runs = () =>
    at.getTime() > Date.now() &&
    trigger.days.some((day) => DAYS.indexOf(day) === (at.getDay() + 6) % 7);
  for (let ahead = 0; ahead < 7 && !runs(); ahead += 1) at.setDate(at.getDate() + 1);
  return { trigger, last, next: { kind: "at", at: at.toISOString() } };
}

const LABEL: Record<Status, string> = {
  needsYou: "Needs you",
  starting: "Starting",
  running: "Running",
  done: "Done",
  idle: "Idle",
  offline: "Offline",
};

const PHASE_STATUS: Record<Phase, Status> = {
  loaded: "idle",
  queued: "starting",
  held: "starting",
  running: "running",
  needsInput: "needsYou",
  stopping: "running",
  finished: "done",
  stopped: "idle",
  failed: "needsYou",
};

const PHASE_TIME: Partial<Record<Phase, "running" | "ended">> = {
  running: "running",
  stopping: "running",
  finished: "ended",
  stopped: "ended",
  failed: "ended",
};

const LOGIN_STATUS: Record<Exclude<typeof Login.Type, "online">, Status> = {
  offline: "offline",
  loading: "starting",
  loggingIn: "starting",
  reconnecting: "starting",
  chooseServer: "needsYou",
  disconnected: "needsYou",
  loggedOut: "offline",
  failed: "needsYou",
  broken: "needsYou",
};

const ACTIVITY = ["Joining battleon", "Killing a Staff of Inversion", "Waiting for the party"];

const scriptName = (id: string) => library.entries.find((each) => each.id === id)?.name ?? id;

function scriptPath(id: string): string {
  const found = library.entries.find((each) => each.id === id);
  return `${found?.folder ?? "scripts"}/${id}.${found?.kind === "skua" ? "cs" : "ts"}`;
}

const active = (tab: Tab) =>
  tab.run !== null && ["queued", "running", "needsInput", "stopping"].includes(tab.run.phase);

function statusOf(tab: Tab | null): Status {
  if (tab === null) return LOGIN_STATUS.offline;
  if (tab.login !== "online") return LOGIN_STATUS[tab.login];
  return PHASE_STATUS[tab.run?.phase ?? "loaded"];
}

const signedOut = (tab: Tab) => ["disconnected", "loggedOut", "failed"].includes(tab.login);

function effective(
  script: string,
  preset?: string | null,
  supplied?: Readonly<Record<string, unknown>>,
): Values {
  const form = inputs(script);
  if (!form) return {};
  const saved = supplied ?? form.presets.find((each) => each.id === preset)?.values ?? form.current;
  const values = { ...initialValues(form.fields, saved, form.defaults) };
  for (const field of form.fields) {
    const chosen = values[field.key];
    if (field.kind === "multiSelect" && Array.isArray(chosen)) {
      values[field.key] = field.options.filter((option) => chosen.includes(option));
    }
  }
  return values;
}

function requested(script: string, source: RunInputs): Values {
  return source.kind === "overrides"
    ? effective(script, null, source.values)
    : effective(script, source.kind === "preset" ? source.id : null);
}

function effect(
  tab: Tab | null,
  script?: string,
  values?: Readonly<Record<string, unknown>>,
  same?: Same,
): RunEffect {
  if (tab === null) return "opens";
  if (active(tab)) {
    const run = tab.run;
    if (
      run &&
      run.script === script &&
      (run.phase !== "needsInput" || tab.dialog) &&
      isDeepStrictEqual(run.values, values)
    ) {
      if (signedOut(tab) && (same === "leave" || run.phase === "queued")) return "logsIn";
      if (same === "leave") return "stays";
    }
    return "stops";
  }
  if (tab.queue.length) return "clears";
  return signedOut(tab) ? "logsIn" : "starts";
}

function actionsOf(tab: Tab | null, owned: boolean): Action[] {
  if (tab === null) return ["launch", "run", "enqueue"];
  if (tab.login === "broken") return ["close"];
  const busy = active(tab);
  const waiting = tab.queue.length;
  const allowed: [boolean, Action][] = [
    [true, "close"],
    [!busy, "run"],
    [busy, "replace"],
    [busy, "stop"],
    [signedOut(tab), "login"],
    [tab.run !== null && !busy, "restart"],
    [true, "enqueue"],
    [tab.dialog !== null, "reply_dialog"],
    [owned && (tab.login === "online" || tab.login === "chooseServer"), "select_server"],
    [busy && !tab.paused && waiting > 0, "skip_current"],
    [tab.paused, "resume_queue"],
    [!tab.paused && waiting > 0, "pause_queue"],
    [waiting > 1, "move_queued"],
    [waiting > 0, "remove_queued"],
    [waiting > 0, "clear_queue"],
  ];
  return allowed.flatMap(([on, action]) => (on ? [action] : []));
}

function blockerOf(tab: Tab | null): Row["blocker"] {
  if (tab === null) return null;
  if (tab.dialog !== null) {
    const { id, request } = tab.dialog;
    return { kind: "dialog", label: "Script prompt", dialogId: id, request };
  }
  switch (tab.login) {
    case "chooseServer":
      return { kind: "chooseServer", label: "Choose server" };
    case "failed":
      return { kind: "loginFailed", label: "Login failed" };
    case "disconnected":
      return { kind: "disconnected", label: "Disconnected" };
    case "broken":
      return { kind: "gameFailed", label: "Couldn't start" };
    default:
      break;
  }
  switch (tab.run?.phase) {
    case "needsInput":
      return { kind: "missingInput", label: "Missing input", jobId: tab.run.id };
    case "failed":
      return { kind: "scriptError", label: "Script error" };
    default:
      return null;
  }
}

function rowOf(account: Account, owned: boolean): Row {
  const { tab } = account;
  const run = tab === null ? account.last : tab.run;
  const online = tab?.login === "online";
  const before = tab?.run ? 1 : 0;
  const status = statusOf(tab);
  const time = run && (tab === null || online) ? PHASE_TIME[run.phase] : undefined;
  return {
    presence: tab === null ? "closed" : "open",
    status,
    statusLabel: LABEL[status],
    login: tab?.login ?? "offline",
    percent: tab?.login === "loading" ? 60 : null,
    attempt: tab?.login === "loggingIn" ? [2, 5] : null,
    tabId: tab?.id ?? null,
    revision: tab === null ? null : 1,
    title: owned ? null : account.name,
    setup: tab?.setup ?? null,
    place: online ? { server: tab.server, area: "battleon", cell: "Enter" } : null,
    character: online ? { class: account.class, level: account.level } : null,
    script: run
      ? {
          id: run.script,
          name: scriptName(run.script),
          path: scriptPath(run.script),
          phase: run.phase,
          activity:
            online && run.phase === "running" ? (ACTIVITY[tab.id % ACTIVITY.length] ?? null) : null,
          time: time === undefined ? null : { kind: time, at: run.since },
        }
      : null,
    blocker: blockerOf(tab),
    queue: {
      paused: tab?.paused ?? false,
      waiting: (tab?.queue ?? []).map((job, at) => ({
        id: job.id,
        index: before + at,
        scriptId: job.script,
        name: scriptName(job.script),
      })),
    },
    actions: actionsOf(tab, owned),
  };
}

export function createMira(listener: { fleet: () => void; log: (event: LogSent) => void }) {
  let ids = 100;
  let revision = 1;
  const nextId = () => ++ids;
  const ago = (minutes: number) => Date.now() - minutes * MINUTE;

  function tab(over: Partial<Tab> = {}): Tab {
    return {
      id: nextId(),
      login: "online",
      server: "Artix",
      run: null,
      dialog: null,
      queue: [],
      paused: false,
      setup: null,
      log: [],
      ...over,
    };
  }
  const job = (script: string, values = effective(script)): Job => ({
    id: nextId(),
    script,
    values,
  });
  const run = (script: string, phase: Phase, minutes: number, values?: Values): Run => ({
    ...job(script, values),
    phase,
    since: ago(minutes),
  });
  const asks = (request: DialogRequest): Partial<Tab> => ({
    run: run("hunt", "needsInput", 3),
    dialog: { id: nextId(), request },
  });
  const account = (name: string, opened: Tab | null = null, last: Run | null = null): Account => ({
    id: name.toLowerCase().replaceAll(" ", "-"),
    name,
    class: "Void Highlord",
    level: 100,
    tab: opened,
    last,
  });

  const accounts = [
    account(
      "Ruby",
      tab({
        run: run("hunt", "running", 47),
        queue: [job("gold"), job("reputation"), job("bank")],
        setup: "Daily bosses",
      }),
    ),
    account("Onyx", tab({ run: run("gold", "running", 192), setup: "Gold farm" })),
    account("Jade", tab()),
    account(
      "Topaz",
      tab(
        asks({
          op: "confirm",
          title: "Spend 5,000 gold?",
          message: "The next fight needs a Scroll of Enrage. Buy ten?",
          confirm: "Buy",
          cancel: "Skip",
        }),
      ),
    ),
    account(
      "Opal",
      tab(
        asks({
          op: "choose",
          title: null,
          message: "Which reward should this account take?",
          choices: ["Hollowborn Reaper", "Exalted Apotheosis", "Keep both for later"],
        }),
      ),
    ),
    account(
      "Beryl",
      tab(
        asks({
          op: "prompt",
          title: null,
          message: "Enter the private room number.",
          default: null,
          placeholder: "1234",
        }),
      ),
    ),
    account("Pearl", tab({ login: "chooseServer" })),
    account("Coral", tab({ login: "loggingIn" })),
    account(
      "Amber",
      tab({ login: "disconnected", run: run("hunt", "queued", 2), queue: [job("bank")] }),
    ),
    account("Jasper", tab({ login: "loggedOut" })),
    account("Garnet", tab({ login: "failed" })),
    account("Agate", tab({ run: run("dailies", "failed", 12) })),
    account("Lapis", tab({ run: run("hunt", "needsInput", 1) })),
    account("Zircon", tab({ run: run("dailies", "finished", 26), setup: "Daily bosses" })),
    account("The Longest Account Name In The Party"),
    account("Quartz", null, run("dailies", "finished", 38)),
    account("Spinel", null, run("hunt", "stopped", 64)),
    account("Citrine"),
  ];
  const manual = [account("Guest", tab({ run: run("bank", "running", 4) }))];
  const launch = { grid: false, newWindow: false };
  const setups: Plan[] = [
    {
      id: "0b0f6a52-3a0f-4c55-9d4e-5a1c2f7e9b11",
      name: "Daily bosses",
      steps: [
        { scriptId: "hunt", presetId: "engineer" },
        { scriptId: "dailies", presetId: null },
        { scriptId: "bank", presetId: null },
      ],
      members: ["ruby", "zircon", "quartz"],
      launch: { grid: true, newWindow: false },
      planned: scheduled(
        { at: "03:00:00", days: DAYS },
        { at: new Date(ago(600)).toISOString(), label: "Started", started: true },
      ),
    },
    {
      id: "6f9619ff-8b86-4d01-b42d-00cf4fc964ff",
      name: "Gold farm",
      steps: [{ scriptId: "gold", presetId: null }],
      members: ["onyx", "jade", "citrine"],
      launch,
      planned: null,
    },
    {
      id: "3f2504e0-4f89-41d3-9a0c-0305e82c3301",
      name: "Nothing in it yet",
      steps: [],
      members: [],
      launch,
      planned: null,
    },
  ];

  const everyone = () => [...accounts, ...manual];
  const changed = () => {
    revision += 1;
    listener.fleet();
  };
  const later = (ms: number, act: () => void) => {
    setTimeout(() => {
      act();
      changed();
    }, ms).unref();
  };

  function write(to: Tab, text: string, level: LogLine["level"] = "info") {
    const line: LogLine = { id: nextId(), at: Date.now(), level, text };
    to.log = [...to.log, line].slice(-KEPT_LINES);
    listener.log({ tabId: to.id, lines: [line] });
  }

  function start(on: Tab, script: string, values = effective(script)) {
    on.run = run(script, "running", 0, values);
    on.dialog = null;
    write(on, `Starting ${scriptName(script)}`);
  }

  function signIn(on: Tab, login: "loading" | "loggingIn" | "reconnecting") {
    on.login = login;
    later(1_500, () => {
      on.login = "online";
      if (on.run?.phase === "queued") start(on, on.run.script, on.run.values);
    });
  }

  function open(owner: Account, script: string | null, values?: Values) {
    const opened = tab({ run: script === null ? null : run(script, "queued", 0, values) });
    owner.tab = opened;
    signIn(opened, "loading");
    return opened;
  }

  function stop(on: Tab) {
    if (on.run !== null) {
      on.run.phase = "stopped";
      on.run.since = Date.now();
      write(on, `Stopped ${scriptName(on.run.script)}`, "warn");
    }
    on.dialog = null;
    on.paused = on.queue.length > 0;
  }

  function advance(on: Tab) {
    const next = on.queue.shift();
    if (next === undefined) on.run = null;
    else start(on, next.script, next.values);
  }

  function close(owner: Account) {
    if (owner.tab !== null) {
      if (active(owner.tab)) stop(owner.tab);
      listener.log({ tabId: owner.tab.id, closed: true });
      owner.last = owner.tab.run;
    }
    owner.tab = null;
    const at = manual.indexOf(owner);
    if (at >= 0) manual.splice(at, 1);
  }

  const ownerOf = (target: Pick<TabTarget, "tabId"> | Pick<AccountTarget, "accountId">) =>
    everyone().find((each) =>
      "tabId" in target ? each.tab?.id === target.tabId : each.id === target.accountId,
    );

  function saved(id: string, draft: SetupDraft, planned: Plan["planned"]): Plan {
    return {
      id,
      name: draft.name,
      launch: draft.launch,
      planned,
      steps: draft.steps.map((step) => ({ ...step })),
      members: [...draft.members],
    };
  }

  function copyName(name: string): string {
    const taken = new Set(setups.map((each) => each.name.toLowerCase()));
    let copy = `${name} copy`;
    for (let n = 2; taken.has(copy.toLowerCase()); n += 1) copy = `${name} copy ${n}`;
    return copy;
  }

  function startSetup(order: Extract<Order, { type: "start_setup" }>, setup: Plan): Reply {
    const [first, ...rest] = setup.steps;
    if (first === undefined) return refused("Choose a script for this setup.");
    if (setup.members.length === 0) return refused("Add at least one account to this setup.");
    const members = accounts.filter((each) => setup.members.includes(each.id));
    const isBusy = (each: Account) => each.tab !== null && active(each.tab);
    const busy = members.filter(isBusy);
    if (busy.length > 0 && order.conflicts === undefined) {
      return refused("Some accounts already have scripts.", {
        names: busy.map((each) => each.name),
        confirm: "demo",
      });
    }
    for (const member of members) {
      if (isBusy(member) && order.conflicts === "skip") continue;
      const queued = isBusy(member) && order.conflicts === "enqueue";
      const on = member.tab ?? open(member, first.scriptId);
      if (queued) {
        on.queue.push(
          ...setup.steps.map((step) => job(step.scriptId, effective(step.scriptId, step.presetId))),
        );
      } else {
        const values = effective(first.scriptId, first.presetId);
        if (on.login === "online") start(on, first.scriptId, values);
        else on.run = run(first.scriptId, "queued", 0, values);
        on.queue = rest.map((step) => job(step.scriptId, effective(step.scriptId, step.presetId)));
      }
      on.setup = setup.name;
    }
    return OK;
  }

  function onSetup(order: Extract<Order, { setupId: string }>, setup: Plan): Reply {
    switch (order.type) {
      case "start_setup":
        return startSetup(order, setup);
      case "stop_setup":
        for (const { tab } of accounts) if (tab?.setup === setup.name) stop(tab);
        return OK;
      case "update_setup":
        setups[setups.indexOf(setup)] = saved(setup.id, order.setup, setup.planned);
        return OK;
      case "duplicate_setup": {
        const id = crypto.randomUUID();
        setups.push({ ...structuredClone(setup), id, name: copyName(setup.name), planned: null });
        return { status: 200, body: { setupId: id } };
      }
      case "delete_setup":
        setups.splice(setups.indexOf(setup), 1);
        return OK;
      case "set_schedule":
        setup.planned = scheduled(order.trigger, null);
        return OK;
      case "clear_schedule":
        setup.planned = null;
        return OK;
    }
  }

  function onTab(
    order: Exclude<
      Order,
      { setupId: string } | { type: "create_setup" | "plan_run" | "check_servers" }
    >,
  ): Reply {
    const target = "target" in order ? order.target : order;
    const owner = ownerOf("accountId" in target ? { accountId: target.accountId } : target);
    if (owner === undefined) return refused("This tab closed. Open the account again.");
    const on = owner.tab;
    switch (order.type) {
      case "launch":
        if (on === null) open(owner, null);
        return OK;
      case "run_account": {
        const values = requested(order.scriptId, order.inputs);
        const plan = effect(on, order.scriptId, values, order.target.same);
        if (plan !== order.target.effect)
          return refused("The run changed. Check the latest status and try again.");
        if (plan === "stays") return OK;
        if (on === null) open(owner, order.scriptId, values);
        else {
          if (plan !== "logsIn" || !active(on)) {
            on.queue = [];
            on.paused = false;
            on.dialog = null;
            if (on.login === "online") start(on, order.scriptId, values);
            else on.run = run(order.scriptId, "queued", 0, values);
          }
          if (signedOut(on)) signIn(on, "loggingIn");
        }
        return OK;
      }
      case "run":
      case "replace":
      case "enqueue": {
        const values = requested(order.scriptId, order.inputs);
        if (on === null) open(owner, order.scriptId, values);
        else if (order.type === "enqueue" && (active(on) || on.paused))
          on.queue.push(job(order.scriptId, values));
        else start(on, order.scriptId, values);
        return OK;
      }
      case "close":
        close(owner);
        return OK;
      default:
        break;
    }
    if (on === null) return refused("This tab closed. Open the account again.");
    switch (order.type) {
      case "stop":
        stop(on);
        return OK;
      case "restart":
        if (on.run !== null) start(on, on.run.script, on.run.values);
        return OK;
      case "login":
        signIn(on, "loggingIn");
        return OK;
      case "select_server":
        on.server = order.server;
        signIn(on, "reconnecting");
        return OK;
      case "reply_dialog":
        if (on.dialog?.id !== order.dialogId) return refused("This prompt was already answered.");
        on.dialog = null;
        if (on.run !== null) on.run.phase = "running";
        return OK;
      case "pause_queue":
        on.paused = true;
        return OK;
      case "resume_queue":
        on.paused = false;
        if (!active(on)) advance(on);
        return OK;
      case "skip_current":
        advance(on);
        return OK;
      case "answer_inputs":
        if (
          on.run?.phase !== "needsInput" ||
          on.dialog !== null ||
          on.run.id !== order.jobId ||
          on.run.script !== order.scriptId
        )
          return refused("The script changed.");
        on.run.values = effective(order.scriptId, null, order.values);
        on.run.phase = "running";
        on.run.since = Date.now();
        return OK;
      case "clear_queue":
        on.queue = [];
        on.paused = false;
        return OK;
      case "remove_queued":
        on.queue = on.queue.filter((each) => each.id !== order.jobId);
        return OK;
      case "move_queued": {
        const from = on.queue.findIndex((each) => each.id === order.jobId);
        const [moved] = from < 0 ? [] : on.queue.splice(from, 1);
        if (moved) on.queue.splice(order.toIndex - (on.run === null ? 0 : 1), 0, moved);
        return OK;
      }
    }
  }

  function dispatch(order: Order): Reply {
    if (order.type === "plan_run") {
      const values = effective(order.scriptId, null, order.values);
      return {
        status: 200,
        body: {
          effects: order.accounts.map((accountId) =>
            effect(ownerOf({ accountId })?.tab ?? null, order.scriptId, values, order.same),
          ),
        },
      };
    }
    if (order.type === "check_servers") return OK;
    if (order.type === "create_setup") {
      const id = crypto.randomUUID();
      setups.push(saved(id, order.setup, null));
      return { status: 200, body: { setupId: id } };
    }
    if (!("setupId" in order)) return onTab(order);
    const setup = setups.find((each) => each.id === order.setupId);
    return setup === undefined ? refused("This setup was deleted.") : onSetup(order, setup);
  }

  function wireSetup(setup: Plan): Setup {
    const tabs = accounts.flatMap(({ tab }) => (tab?.setup === setup.name ? [tab] : []));
    const count = (status: Status) => tabs.filter((each) => statusOf(each) === status).length;
    const [first, ...rest] = setup.steps.map((step) => scriptName(step.scriptId));
    const running = count("running");
    const waiting = count("starting");
    return {
      ...setup,
      steps: setup.steps.map((step) => ({
        ...step,
        name: scriptName(step.scriptId),
        presetName:
          library.entries
            .find((each) => each.id === step.scriptId)
            ?.presets.find((each) => each.id === step.presetId)?.name ?? null,
      })),
      summary: first === undefined ? null : [first, ...rest].join(", "),
      running,
      waiting,
      needsYou: count("needsYou"),
      stoppable: running + waiting > 0,
    };
  }

  for (const { tab } of everyone()) {
    if (tab?.run) write(tab, `Starting ${scriptName(tab.run.script)}`);
    if (tab?.run?.phase === "failed") write(tab, "Couldn't find the boss room", "error");
  }

  return {
    fleet: (): Wire => ({
      api: API,
      instance: "demo",
      revision,
      accountsRevision: 1,
      scriptsRevision: 1,
      recentScript: "hunt",
      clock: {
        zone: Intl.DateTimeFormat().resolvedOptions().timeZone,
        refresh: "21:00",
        defaultStart: "21:05:00",
      },
      accounts: accounts.map((each) => ({
        ...rowOf(each, true),
        id: each.id,
        name: each.name,
        username: each.id,
        preferredServer: null,
        launchJob: null,
        runEffect: effect(each.tab),
      })),
      tabs: manual.map((each) => rowOf(each, false)),
      setups: setups.map(wireSetup),
    }),
    send(order: Order): Reply {
      const reply = dispatch(order);
      if (order.type !== "plan_run") changed();
      return reply;
    },
    sendAll({ commands }: { commands: readonly Order[] }): Reply {
      const answers = commands.map(dispatch);
      changed();
      return { status: 200, body: answers.map((each) => ({ body: null, ...each })) };
    },
    log: (tabId: number) => everyone().find((each) => each.tab?.id === tabId)?.tab?.log ?? null,
    work() {
      for (const { tab } of everyone()) {
        if (tab?.login === "online" && tab.run?.phase === "running") {
          write(tab, ACTIVITY[Math.floor(Math.random() * ACTIVITY.length)] ?? "");
        }
      }
    },
  };
}
