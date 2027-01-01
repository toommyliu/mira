import { settle } from "@ui-sdk/core/testing";
import { createAgent } from "@ui-sdk/solid/agent";
import { type JSX, render } from "@solidjs/web";
import { Show, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { AccountView } from "../src/account.tsx";
import { API, type Entry, type Fleet, type Servers, scripts } from "../src/api.ts";
import { DAYS } from "../src/facts.ts";
import { ServerPicker } from "../src/blocker.tsx";
import { type Order, type Sent, blocked } from "../src/commands.ts";
import { type Member, keyText, members } from "../src/fleet.ts";
import { type LogItem, emptyLog, logText } from "../src/log.ts";
import { Overview } from "../src/overview.tsx";
import { pathOf } from "../src/route.ts";
import {
  ALIASES_KEY,
  NO_ALIASES,
  learn,
  mergeAliases,
  redacted,
  saveAliases,
  savedAliases,
} from "../src/redact.ts";
import { RunDialog } from "../src/run.tsx";
import { createScriptList } from "../src/scripts.ts";
import { SetupDialog } from "../src/setup.tsx";
import { Dashboard } from "../src/shell.tsx";
import type { Link, ServerDirectory } from "../src/stream.ts";
import { Act, type Remote, RemoteContext } from "../src/ui.tsx";
import {
  DAILY,
  FARM,
  account,
  entry,
  fleet,
  live,
  only,
  row,
  setup,
  step,
  token,
} from "./fixtures.ts";

const agent = createAgent();

const LIBRARY = {
  sources: [],
  entries: ["hunt", "farm"].map((id) => ({
    id,
    source: null,
    folder: "Bosses",
    name: id === "hunt" ? "Hunt Ultra" : "Farm gold",
    description: null,
    tags: [],
    kind: "typescript",
    presets: id === "hunt" ? [{ id: "engineer", name: "Engineer" }] : [],
  })),
};
const input = { group: null, description: null };
const ENGINEER = {
  id: "engineer",
  name: "Engineer",
  values: { boss: "Ultra Engineer", kills: 9 },
};
const INPUTS = {
  unread: false,
  presets: [],
  current: {},
  defaults: {},
  fields: [
    { ...input, key: "boss", label: "Boss", kind: "text", required: true, default: "" },
    {
      ...input,
      key: "names",
      label: "Item names",
      kind: "multiText",
      required: true,
      default: ["Aura"],
    },
    {
      ...input,
      key: "kills",
      label: "Kills",
      kind: "number",
      integer: false,
      min: 0,
      max: 100,
      default: 5,
    },
    { ...input, key: "bank", label: "Bank drops", kind: "boolean", default: false },
    {
      ...input,
      key: "drops",
      label: "Drops",
      kind: "multiSelect",
      options: ["Gold", "Gems"],
      default: ["Gold"],
    },
  ],
};

let unmount: (() => void) | undefined;

beforeEach(() => {
  vi.stubGlobal("fetch", (path: string) =>
    Promise.resolve(
      Response.json(
        path.endsWith("/inputs")
          ? path.includes("/farm/")
            ? { ...INPUTS, current: { boss: "Binky", kills: 12 } }
            : { ...INPUTS, presets: [ENGINEER] }
          : LIBRARY,
      ),
    ),
  );
});
afterEach(() => {
  vi.restoreAllMocks();
  sessionStorage.clear();
  unmount?.();
  unmount = undefined;
  if (vi.isFakeTimers()) vi.runAllTimers();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.clear();
  document.body.replaceChildren();
});

function show(start: Fleet, view: (list: () => Member[]) => JSX.Element, connection: Link = live) {
  const [link, setLink] = createSignal(connection);
  const [current, setCurrent] = createSignal(start);
  const [servers, setServers] = createSignal<ServerDirectory | null>(null);
  const orders: Order[] = [];
  const previews: Extract<Order, { type: "plan_run" }>[] = [];
  const plans: (Sent | Promise<Sent>)[] = [];
  const replies: (Sent | Promise<Sent>)[] = [];
  const reported: Sent[] = [];
  const failed: string[] = [];
  const list = () => members(current());
  const send = (order: Order) => {
    if (order.type === "plan_run") {
      previews.push(order);
      return Promise.resolve(
        plans.shift() ?? {
          kind: "ok" as const,
          setupId: null,
          effects: order.accounts.map(() => "stops" as const),
        },
      );
    }
    orders.push(order);
    return Promise.resolve(replies.shift() ?? { kind: "ok" as const, setupId: null });
  };
  const remote: Remote = {
    token,
    link,
    fleet: current,
    servers,
    unredacted: current,
    redacting: () => false,
    members: list,
    now: () => 0,
    blocked: () => blocked(link()),
    send,
    sendAll: (jobs) =>
      Promise.all(jobs.map(async (job) => ({ ...job, sent: await send(job.order) }))),
    act: send,
    report: (sent) => {
      reported.push(sent);
    },
    fail: (problem) => {
      failed.push(problem);
    },
    go() {},
    path: (to) => pathOf(to, null),
    memberKey: keyText,
    signOut() {},
    scripts: createScriptList(token),
  };
  const root = document.body.appendChild(document.createElement("div"));
  unmount = render(() => <RemoteContext value={remote}>{view(list)}</RemoteContext>, root);
  return {
    orders,
    previews,
    plans,
    replies,
    reported,
    failed,
    update: setCurrent,
    connect: setLink,
    setServers,
  };
}

function find<T extends HTMLElement>(selector: string, name?: string): T {
  return only(
    [...document.querySelectorAll<T>(selector)].filter(
      (element) =>
        name === undefined || (element.ariaLabel ?? element.textContent)?.trim() === name,
    ),
  );
}

const described = (element: HTMLElement) =>
  (element.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent);

const queued = (...names: string[]) =>
  fleet({
    accounts: [
      account("ruby", {
        queue: {
          paused: false,
          waiting: names.map((name, index) => ({
            id: Number(name.slice(1)),
            index,
            scriptId: null,
            name,
          })),
        },
        actions: [
          "stop",
          "skip_current",
          "pause_queue",
          "move_queued",
          "remove_queued",
          "clear_queue",
        ],
      }),
    ],
  });

const page = (list: () => Member[]) => (
  <AccountView
    memberKey={only(list()).key}
    back={{ kind: "all" }}
    log={emptyLog(null)}
    onBack={() => {}}
    onRun={() => {}}
  />
);

const dialog = () => (
  <RunDialog request={{ kind: "scope", scope: { kind: "all" }, picks: null }} onClose={() => {}} />
);

async function act(...steps: [ref: string, action: string, ...args: unknown[]][]) {
  const done = await agent.act({
    steps: steps.map(([ref, action, ...args]) => ({ ref, action, args })),
  });
  expect(done.error).toBeUndefined();
  await settle();
}

const inputsShown = () =>
  vi.waitFor(() => expect(document.querySelector(".detail-inputs")).not.toBeNull());
const pickScript = async (id: string) => {
  await act(["Script library", "setValue", id]);
  await inputsShown();
};
const choosePreset = async (name: string) => {
  find(".presets button").click();
  await settle();
  find('[role="menuitemradio"]', name).click();
  await settle();
};
const serve = (inputs: (path: string) => unknown, library: unknown = LIBRARY) =>
  vi.stubGlobal("fetch", (path: string) =>
    Promise.resolve(Response.json(path.endsWith("/inputs") ? inputs(path) : library)),
  );
const fieldValue = (label: string) => {
  const id = find<HTMLLabelElement>(".detail-inputs label", label).htmlFor;
  return find<HTMLInputElement>(`#${CSS.escape(id)}`).value;
};

test("an agent can fill in and send a run", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby"), account("onyx")] }), dialog);
  await settle();
  await pickScript("hunt");

  for (const entry of agent
    .snapshot()
    .filter((each) => !each.offPage && each.component !== "scroll-area")) {
    expect(entry.label, `${entry.component} ${entry.ref} has no name`).toBeTruthy();
  }
  await act(
    ["Boss", "setValue", "Nulgath"],
    ["Item names", "setValue", "Aura\nGem"],
    ["Kills", "setValue", "20"],
    ["Bank drops", "setChecked", true],
    ["Drops", "setValue", ["Gems", "Gold"]],
    ["Accounts", "setValue", ["account:onyx"]],
    ["Run on 1 account", "press"],
  );
  expect(orders).toEqual([
    expect.objectContaining({
      type: "run_account",
      scriptId: "hunt",
      inputs: {
        kind: "overrides",
        values: {
          boss: "Nulgath",
          names: ["Aura", "Gem"],
          kills: 20,
          bank: true,
          drops: ["Gold", "Gems"],
        },
      },
    }),
  ]);
});

test("a field left invalid is described by its error", async () => {
  show(fleet({ accounts: [account("ruby")] }), dialog);
  await settle();
  await pickScript("hunt");
  const boss = find<HTMLInputElement>("input[type=text], input:not([type])");
  boss.focus();
  boss.blur();
  await settle();
  expect(described(boss)).toContain("Enter Boss");
  expect(boss.getAttribute("aria-invalid")).toBe("true");
});

test("a number stays as typed and doesn't carry over to another script", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby")] }), dialog);
  await settle();
  const kills = () => find<HTMLInputElement>("input[type=number]").value;
  await act(["Accounts", "setValue", ["account:ruby"]]);
  await pickScript("hunt");
  await act(["Boss", "setValue", "Nulgath"]);
  for (const typed of ["0", "0.0", "0.05"]) {
    await act(["Kills", "setValue", typed]);
    expect(kills()).toBe(typed);
  }
  await act(["Run on 1 account", "press"]);

  await pickScript("farm");
  expect(kills()).toBe("12");
  await act(["Run on 1 account", "press"]);
  expect(orders).toMatchObject([
    { scriptId: "hunt", inputs: { values: { kills: 0.05 } } },
    { scriptId: "farm", inputs: { kind: "current" } },
  ]);
});

const FREE = { script: null, status: "idle", statusLabel: "Idle", actions: ["run", "enqueue"] };
const FOUR = [account("ruby"), account("onyx"), account("jade", FREE), account("opal", FREE)];
const targetRow = (name: string) => {
  const row = find(".target-name", name).closest<HTMLElement>('[role="option"]');
  if (row === null) throw new Error(`${name} has no row`);
  return row;
};
const pickedNames = () =>
  [...document.querySelectorAll('.target[aria-selected="true"] .target-name')].map(
    (name) => name.textContent,
  );
const why = () => find("#run-why").textContent.trim();
const scriptName = () => find(".detail h3").textContent;
const searchScripts = () => find<HTMLInputElement>("input", "Search scripts");

const REFUSED = { kind: "refused" as const, status: 409, names: [], confirm: null };

test("a script opens with its saved inputs filled in and runs with them", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await inputsShown();
  expect([fieldValue("Boss"), fieldValue("Kills")]).toEqual(["Binky", "12"]);
  await act(["Item names", "setValue", `${fieldValue("Item names")}\n`]);

  await act(["Run on 1 account", "press"]);
  expect(orders).toMatchObject([{ scriptId: "farm", inputs: { kind: "current" } }]);
});

test("a preset fills in the fields, and edits to it go with the run", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await pickScript("hunt");
  expect(why()).toBe("Enter Boss");

  await choosePreset("Engineer");
  expect([fieldValue("Boss"), fieldValue("Kills")]).toEqual(["Ultra Engineer", "9"]);

  await act(["Kills", "setValue", "10"]);
  expect(find(".presets").textContent).toContain("Edited");
  await act(["Kills", "setValue", "9"]);
  expect(find(".presets").textContent).not.toContain("Edited");

  await act(["Kills", "setValue", "11"], ["Run on 1 account", "press"]);
  expect(orders).toMatchObject([
    { inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 11 } } },
  ]);
});

test("Run overrides only the saved inputs or presets with recovered fields", async () => {
  serve(() => ({
    ...INPUTS,
    current: { boss: "Binky", kills: 5, drops: ["Gems"] },
    replaced: ["kills"],
    presets: [
      { ...ENGINEER, values: { ...ENGINEER.values, drops: ["Gold"] }, replaced: ["drops"] },
      { ...ENGINEER, id: "daily", name: "Daily" },
    ],
  }));
  const { orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await pickScript("hunt");
  expect(fieldValue("Kills")).toBe("5");
  await act(["Run on 1 account", "press"]);
  await choosePreset("Daily");
  await act(["Run on 1 account", "press"]);
  await choosePreset("Engineer");
  await act(["Run on 1 account", "press"]);
  await act(["Kills", "setValue", "101"]);
  expect(why()).toBe("Kills needs 100 or less");
  await act(["Kills", "setValue", "7"], ["Run on 1 account", "press"]);
  expect(orders).toMatchObject([
    { inputs: { kind: "overrides", values: { boss: "Binky", kills: 5, drops: ["Gems"] } } },
    { inputs: { kind: "preset", id: "daily" } },
    {
      inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 9, drops: ["Gold"] } },
    },
    {
      inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 7, drops: ["Gold"] } },
    },
  ]);
});

test("a preset deleted on the Mac has to be chosen again", async () => {
  const { replies, orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await pickScript("hunt");
  await choosePreset("Engineer");
  serve(() => INPUTS, {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) => ({ ...each, presets: [] })),
  });
  replies.push({ ...REFUSED, status: 422, error: "The preset was deleted." });
  await act(["Run on 1 account", "press"]);

  await vi.waitFor(() => find("button", "Presets: Missing preset"));
  expect(why()).toContain("Couldn't run on 1 account. See why in the list.");
  expect(why()).toContain("Choose another preset");
  expect(find("button", "Run on 1 account").ariaDisabled).toBe("true");
  expect(orders).toHaveLength(1);

  await choosePreset("No preset");
  await inputsShown();
  await act(["Boss", "setValue", "Nulgath"], ["Run on 1 account", "press"]);
  expect(orders[1]).toMatchObject({ inputs: { values: { boss: "Nulgath" } } });
});

test("a refused run waits for the inputs to load again before it can resend the edits", async () => {
  const { replies, orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await inputsShown();
  await act(["Kills", "setValue", "33"]);
  vi.stubGlobal("fetch", (path: string) =>
    path.endsWith("/inputs") ? new Promise(() => {}) : Promise.resolve(Response.json(LIBRARY)),
  );
  replies.push({ ...REFUSED, status: 422, error: "The inputs changed." });
  await press("Run on 1 account");

  await vi.waitFor(() => expect(why()).toContain("Inputs haven't loaded"));
  await press("Run on 1 account");
  expect(orders).toHaveLength(1);
});

test("passing over scripts loads inputs only for the one it stops on", async () => {
  const asked: string[] = [];
  serve((path) => {
    asked.push(path);
    return INPUTS;
  });
  show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await inputsShown();
  asked.length = 0;
  for (const name of ["Hunt Ultra", "Farm gold", "Hunt Ultra", "Farm gold", "Hunt Ultra"]) {
    find(".script", name).click();
    flush();
    expect(scriptName()).toBe(name);
  }
  await inputsShown();
  expect(asked).toEqual(["/api/v1/scripts/hunt/inputs"]);
});

test("a Skua script runs with edited inputs once they load, and passing it by cancels the read", async () => {
  const signals: (AbortSignal | null | undefined)[] = [];
  const answers: ((response: Response) => void)[] = [];
  const skua = {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) => ({ ...each, kind: "skua", presets: [ENGINEER] })),
  };
  vi.stubGlobal("fetch", (path: string, init?: RequestInit) => {
    if (!path.endsWith("/inputs")) return Promise.resolve(Response.json(skua));
    signals.push(init?.signal);
    return new Promise<Response>((answer) => {
      answers.push(answer);
    });
  });
  const { orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await vi.waitFor(() => expect(signals).toHaveLength(1));
  await settle();
  expect(why()).toBe("Inputs haven't loaded");
  await press("Run on 1 account");
  await act(["Script library", "setValue", "hunt"]);
  await vi.waitFor(() => expect(signals).toHaveLength(2));
  expect(signals.map((signal) => signal?.aborted)).toEqual([true, false]);

  answers[1]?.(Response.json({ ...INPUTS, presets: [ENGINEER] }));
  await inputsShown();
  await choosePreset("Engineer");
  await act(["Kills", "setValue", "11"], ["Run on 1 account", "press"]);
  expect(orders).toMatchObject([
    { scriptId: "hunt", inputs: { values: { boss: "Ultra Engineer", kills: 11 } } },
  ]);
});

test("a script whose inputs Mira couldn't read runs with its saved ones and offers no presets", async () => {
  serve(() => ({ ...INPUTS, fields: [], unread: true, presets: [ENGINEER] }));
  const { orders } = show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await vi.waitFor(() =>
    expect(find(".detail .note").textContent).toContain("Mira couldn't read this script's inputs"),
  );
  expect(document.querySelector(".presets")).toBeNull();
  await press("Run on 1 account");
  expect(orders).toMatchObject([{ inputs: { kind: "current" } }]);
});

const slash = async (from: HTMLElement) => {
  from.focus();
  from.dispatchEvent(new KeyboardEvent("keydown", { key: "/", bubbles: true, cancelable: true }));
  await settle();
  return document.activeElement;
};

test("slash goes to script search unless someone is typing", async () => {
  show(fleet({ accounts: [account("ruby", FREE)] }), dialog);
  await settle();
  await inputsShown();
  expect(await slash(find('.script[aria-selected="true"]'))).toBe(searchScripts());
  expect(await slash(targetRow("ruby"))).toBe(searchScripts());
  const boss = find<HTMLInputElement>(".detail-inputs input:not([type])");
  expect(await slash(boss)).toBe(boss);
});

async function dragOver(
  { rows, view, columns = 1 }: { rows: readonly HTMLElement[]; view: string; columns?: number },
  [from, ...to]: readonly HTMLElement[],
  read: () => unknown,
  end: "drop" | "escape" = "drop",
) {
  const place = (row: HTMLElement | undefined) => {
    const at = row === undefined ? -1 : rows.indexOf(row);
    return new DOMRect((at % columns) * 300, Math.floor(at / columns) * 30, 300, 30);
  };
  for (const row of rows) vi.spyOn(row, "getBoundingClientRect").mockReturnValue(place(row));
  vi.spyOn(find(view), "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, columns * 300, Math.ceil(rows.length / columns) * 30),
  );
  const fire = (type: string, over: HTMLElement | undefined) =>
    from?.dispatchEvent(
      new PointerEvent(type, {
        clientX: place(over).x + 100,
        clientY: place(over).y + 15,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        buttons: type === "pointerup" ? 0 : 1,
        bubbles: true,
        cancelable: true,
      }),
    );
  const seen: unknown[] = [];
  fire("pointerdown", from);
  for (const row of to) {
    fire("pointermove", row);
    await new Promise(requestAnimationFrame);
    await settle();
    seen.push(read());
  }
  if (end === "escape") {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  }
  fire("pointerup", to.at(-1));
  await settle();
  return seen;
}

const dragRows = (from: string, to: readonly string[], end?: "drop" | "escape") =>
  dragOver(
    { rows: [...document.querySelectorAll<HTMLElement>(".target")], view: ".target-list" },
    [from, ...to].map(targetRow),
    pickedNames,
    end,
  );

test("a saved run skips paused queues until picked and warns before clearing them", async () => {
  const paused = account("opal", {
    ...FREE,
    tabId: 2,
    runEffect: "clears",
    queue: { paused: true, waiting: [{ id: 9, index: 0, name: "Hunt", scriptId: "hunt" }] },
  });
  const { orders } = show(fleet({ accounts: [account("jade", FREE), paused] }), dialog);
  await settle();
  expect(pickedNames()).toEqual(["jade"]);
  await act(["Accounts", "setValue", ["account:opal"]]);
  expect(targetRow("opal").textContent).toContain("Clears its queue");
  expect(why()).toBe("Running now clears its queue.");
  await press("Run on 1 account");
  expect(orders).toMatchObject([
    {
      type: "run_account",
      target: { accountId: "opal", tabId: 2, revision: 7, effect: "clears", same: "leave" },
    },
  ]);
});

test("a signed-out saved account logs in and a waiting launch replaces the displayed queue", async () => {
  const signedOut = account("jade", {
    ...FREE,
    login: "loggedOut",
    actions: ["enqueue", "login"],
    runEffect: "logsIn",
  });
  const waiting = account("opal", {
    tabId: null,
    revision: null,
    login: "offline",
    presence: "waitingToOpen",
    runEffect: "clears",
    launchJob: 11,
  });
  const { orders } = show(fleet({ accounts: [signedOut, waiting] }), dialog);
  await settle();
  await act(["Accounts", "setValue", ["account:jade", "account:opal"]]);
  expect(why()).toBe("Running now clears 1 queue and logs in 1 account first.");
  await press("Run on 2 accounts");
  expect(orders).toMatchObject([
    { type: "run_account", target: { accountId: "jade", effect: "logsIn" } },
    { type: "run_account", target: { accountId: "opal", effect: "clears", launchJob: 11 } },
  ]);
});

test("a bulk run leaves identical work alone and checks again when inputs change", async () => {
  const { orders, previews, plans, update } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  await pickScript("hunt");
  await choosePreset("Engineer");
  plans.push({ kind: "ok", setupId: null, effects: ["stays"] });
  await act(["Accounts", "setValue", ["account:ruby", "account:jade"]]);
  expect(previews).toMatchObject([{ accounts: ["ruby"], values: { kills: 9 }, same: "leave" }]);
  expect(targetRow("ruby").textContent).toContain("Already running");
  expect(why()).toBe("1 account is already running this script.");
  update(fleet({ accounts: FOUR, revision: 2 }));
  await settle();
  expect(previews).toHaveLength(1);
  await press("Run on 2 accounts");
  expect(orders).toMatchObject([{ type: "run_account", target: { accountId: "jade" } }]);
  await act(["Kills", "setValue", "11"]);
  expect(previews.at(-1)?.values.kills).toBe(11);
  expect(why()).toBe("Running now stops 1 script.");
});

test("the preview keeps saved and preset lines intact and cleans only overrides", async () => {
  const current = { boss: "Binky", names: ["  Aura  "] };
  const preset = { ...ENGINEER.values, names: [" Gem "] };
  serve(() => ({ ...INPUTS, current, presets: [{ ...ENGINEER, values: preset }] }));
  const { orders, previews } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  await pickScript("hunt");
  await act(["Accounts", "setValue", ["account:ruby"]]);
  expect(previews.at(-1)?.values.names).toEqual(current.names);
  await press("Run on 1 account");
  expect(orders.at(-1)).toMatchObject({ inputs: { kind: "current" } });
  await choosePreset("Engineer");
  expect(previews.at(-1)?.values.names).toEqual(preset.names);
  await press("Run on 1 account");
  expect(orders.at(-1)).toMatchObject({ inputs: { kind: "preset", id: "engineer" } });
  await act(["Item names", "setValue", " Bone "]);
  expect(previews.at(-1)?.values.names).toEqual(["Bone"]);
  await press("Run on 1 account");
  expect(orders.at(-1)).toMatchObject({
    inputs: { kind: "overrides", values: previews.at(-1)?.values },
  });
});

test("a stale bulk run keeps matching accounts selected for the new input preview", async () => {
  const { orders, plans, replies } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  await pickScript("hunt");
  await choosePreset("Engineer");
  plans.push({ kind: "ok", setupId: null, effects: ["stays"] });
  await act(["Accounts", "setValue", ["account:ruby", "account:jade", "account:opal"]]);
  replies.push({ ...REFUSED, status: 412, error: "The inputs changed." });
  await press("Run on 3 accounts");
  expect(orders).toMatchObject([
    { target: { accountId: "jade" } },
    { target: { accountId: "opal" } },
  ]);
  expect(pickedNames()).toEqual(["ruby", "jade"]);
});

test("changing saved inputs on the Mac replans an open bulk run around local edits", async () => {
  const accounts = [account("ruby"), account("jade", FREE)];
  const saved = (boss: string, kills: number, presetsRevision: number) =>
    serve(() => ({ ...INPUTS, current: { boss, kills } }), {
      ...LIBRARY,
      entries: LIBRARY.entries.map((each) =>
        each.id === "hunt" ? { ...each, presetsRevision, presets: [] } : each,
      ),
    });
  saved("Binky", 3, 0);
  const { orders, previews, plans, update } = show(fleet({ accounts }), dialog);
  await settle();
  await pickScript("hunt");
  plans.push({ kind: "ok", setupId: null, effects: ["stays"] });
  await act(["Accounts", "setValue", ["account:ruby", "account:jade"]]);
  expect(why()).toContain("already running");
  saved("Binky", 4, 1);
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(why()).toBe("Running now stops 1 script."));
  expect(previews.at(-1)?.values.kills).toBe(4);
  await press("Run on 2 accounts");
  expect(orders).toMatchObject([
    {
      type: "run_account",
      target: { accountId: "ruby", inputsRevision: 1, effect: "stops" },
      inputs: { kind: "current" },
    },
    {
      type: "run_account",
      target: { accountId: "jade", inputsRevision: 1 },
      inputs: { kind: "current" },
    },
  ]);
  await act(["Kills", "setValue", "7"]);
  saved("Nulgath", 5, 2);
  update(fleet({ accounts, scriptsRevision: 3 }));
  await vi.waitFor(() =>
    expect(previews.at(-1)?.values).toMatchObject({ boss: "Nulgath", kills: 7 }),
  );
  await press("Run on 2 accounts");
  expect(orders.at(-1)).toMatchObject({
    target: { inputsRevision: 2 },
    inputs: { kind: "overrides", values: previews.at(-1)?.values },
  });
});

test("a run starts with the accounts that are ready, and can pick all or none", async () => {
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  const all = () => find('[role="checkbox"]', "All accounts");
  expect(pickedNames()).toEqual(["jade", "opal"]);
  expect(all().ariaChecked).toBe("mixed");
  all().click();
  await settle();
  expect(pickedNames()).toEqual(["ruby", "onyx", "jade", "opal"]);
  expect(all().ariaChecked).toBe("true");
  await press("Clear");
  expect(pickedNames()).toEqual([]);
  expect(all().ariaChecked).toBe("false");
  expect(why()).toBe("Choose at least one account");
});

test("the Select menu replaces the picked accounts with a setup's", async () => {
  show(fleet({ accounts: FOUR, setups: [setup({ members: ["onyx", "opal"] })] }), dialog);
  await settle();
  await press("Select");
  find('[role="menuitem"]', "Daily2").click();
  await settle();
  expect(pickedNames()).toEqual(["onyx", "opal"]);
});

test("dragging down the accounts picks them, and dragging back lets go", async () => {
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  await press("Clear");
  expect(await dragRows("ruby", ["jade", "onyx"])).toEqual([
    ["ruby", "onyx", "jade"],
    ["ruby", "onyx"],
  ]);
  expect(pickedNames()).toEqual(["ruby", "onyx"]);
  await dragRows("onyx", ["ruby"]);
  expect(pickedNames()).toEqual([]);
});

test("Escape during a drag puts the picked accounts back and keeps the dialog", async () => {
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  expect(await dragRows("ruby", ["onyx"], "escape")).toEqual([["ruby", "onyx", "jade", "opal"]]);
  expect(pickedNames()).toEqual(["jade", "opal"]);
  expect(find('[role="dialog"] h2').textContent).toBe("Run script");
});

test("scripts outside a folder come first, and the chosen one shows its folder", async () => {
  const place = () => document.querySelector(".detail-head p")?.textContent ?? null;
  const script = (id: string, over: Partial<Entry>) => ({ ...entry(id), ...over });
  vi.stubGlobal("fetch", () =>
    Promise.resolve(
      Response.json({
        sources: [],
        entries: [
          script("daily", { folder: "Bosses" }),
          script("tidy", {}),
          script("legion", { folder: "Bosses" }),
        ],
      }),
    ),
  );
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  const library = [...document.querySelectorAll(".library-list :is(.folder, .script-name)")];
  expect(library.map((each) => each.textContent)).toEqual(["tidy", "Bosses", "daily", "legion"]);
  expect([scriptName(), place()]).toEqual(["tidy", null]);
  await act(["Script library", "setValue", "daily"]);
  expect([scriptName(), place()]).toEqual(["daily", "Bosses"]);
});

test("scripts with the same name and folder show the package they come from", async () => {
  const twin = { name: "Hunt Ultra", folder: "Bosses" };
  serve(() => INPUTS, {
    sources: [{ id: 1, name: "boss-pack", kind: "package" }],
    entries: [
      { ...entry("hunt"), ...twin },
      { ...entry("hunt-pack"), ...twin, source: 1 },
      { ...entry("farm"), folder: "Bosses", source: 1 },
    ],
  });
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  const rows = [...document.querySelectorAll(".script")];
  expect(rows.map((row) => row.querySelector(".script-source")?.textContent ?? null)).toEqual([
    null,
    "boss-pack",
    null,
  ]);
  expect(find(".detail-head p").textContent).toBe("Bosses");
  await act(["Script library", "setValue", "hunt-pack"]);
  expect(find(".detail-head p").textContent).toBe("Bosses · boss-pack");
});

test("a search with no matches can't run the script that was chosen before it", async () => {
  const { orders } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  await act(["Search scripts", "setValue", "goldz"]);
  expect(why()).toBe("No scripts match");
  await key(searchScripts(), { key: "Enter", ctrlKey: true });
  expect(orders).toEqual([]);
  await act(["Search scripts", "setValue", ""]);
  await key(searchScripts(), { key: "Enter", ctrlKey: true });
  expect(orders).toMatchObject([{ scriptId: "farm" }, { scriptId: "farm" }]);
});

test("running waits for a queue request that hasn't finished", async () => {
  const { orders, replies } = show(fleet({ accounts: [account("ruby")] }), dialog);
  await settle();
  targetRow("ruby").click();
  await settle();
  replies.push(new Promise<Sent>(() => {}));
  await press("Add to queue");
  await press("Run on 1 account");
  expect(orders.map(({ type }) => type)).toEqual(["enqueue"]);
});

test("searching picks the first match, and arrow keys move from the search field", async () => {
  show(fleet({ accounts: FOUR }), dialog);
  await settle();
  expect(scriptName()).toBe("Farm gold");
  await act(["Search scripts", "setValue", "hunt"]);
  expect(scriptName()).toBe("Hunt Ultra");
  await act(["Search scripts", "setValue", ""]);
  expect(scriptName()).toBe("Hunt Ultra");
  searchScripts().focus();
  await key(searchScripts(), { key: "ArrowDown" });
  expect(scriptName()).toBe("Farm gold");
  await key(searchScripts(), { key: "ArrowUp" });
  await key(searchScripts(), { key: "ArrowUp" });
  expect(scriptName()).toBe("Hunt Ultra");
  expect(document.activeElement).toBe(searchScripts());
});

for (const [place, from] of [
  ["the search field", searchScripts],
  ["an account", () => targetRow("ruby")],
  ["a script", () => find(".library-list").querySelector<HTMLElement>('[role="option"]')],
] as const) {
  test(`the run shortcut runs once from ${place}`, async () => {
    const { orders } = show(fleet({ accounts: FOUR }), dialog);
    await settle();
    const target = from();
    if (target === null) throw new Error(`${place} is missing`);
    target.focus();
    await key(target, { key: "Enter", ctrlKey: true });
    expect(orders).toMatchObject([
      { type: "run_account", scriptId: "farm" },
      { type: "run_account", scriptId: "farm" },
    ]);
  });
}

test("accounts that refuse a run stay picked with the reason on their row", async () => {
  const { orders, replies } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  replies.push({ kind: "ok", setupId: null }, { ...REFUSED, error: "Opal is being edited." });
  await press("Run on 2 accounts");
  expect(pickedNames()).toEqual(["opal"]);
  expect(targetRow("opal").textContent).toContain("Opal is being edited.");
  expect(why()).toBe("Couldn't run on 1 account. See why in the list.");

  await press("Clear");
  expect(why()).toBe("Choose at least one account");
  targetRow("opal").click();
  await settle();
  orders.length = 0;
  await press("Run on 1 account");
  expect(orders).toHaveLength(1);
});

test("the footer counts what a run stops however many accounts are picked", async () => {
  const { orders } = show(
    fleet({ accounts: [...FOUR, ...["beryl", "coral"].map((id) => account(id))] }),
    dialog,
  );
  await settle();
  find('[role="checkbox"]', "All accounts").click();
  await settle();
  expect(why()).toBe("Running now stops 4 scripts.");
  expect(targetRow("ruby").textContent).toContain("Stops Hunt");
  await press("Add to queue");
  expect(orders.map(({ type }) => type)).toEqual(Array(6).fill("enqueue"));
});

const onPhone = () =>
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(max-width: 600px)",
    addEventListener() {},
    removeEventListener() {},
  }));

const names = () =>
  [...document.querySelectorAll(".accounts .nav-name")].map((name) => name.textContent);

test("an account that starts to need you moves to the top and keeps focus", async () => {
  const link = () => document.querySelector<HTMLElement>(".accounts [href='/account/ruby']");
  const { update } = show(fleet({ accounts: [account("jade"), account("ruby")] }), () => (
    <Overview
      scope={{ kind: "all" }}
      filter={null}
      onFilter={() => {}}
      onBack={() => {}}
      onRun={() => {}}
      onEditSetup={() => {}}
    />
  ));
  await settle();
  expect(names()).toEqual(["jade", "ruby"]);
  link()?.focus();
  update(fleet({ accounts: [account("jade"), account("ruby", { status: "needsYou" })] }));
  await settle();
  expect(names()).toEqual(["ruby", "jade"]);
  expect(document.activeElement).toBe(link());
});

test("removing queued scripts keeps focus on the next Remove, then the heading", async () => {
  const { update } = show(queued("#1", "#2", "#3"), page);
  await settle();
  find("button", "Remove #2 from the queue").focus();
  update(queued("#1", "#3"));
  await settle();
  expect(document.activeElement?.ariaLabel).toBe("Remove #3 from the queue");
  update(queued("#1"));
  await settle();
  expect(document.activeElement?.ariaLabel).toBe("Remove #1 from the queue");
  update(queued());
  await settle();
  expect(document.activeElement?.id).toBe("pane-title");
});

test("a queued script's button is named after the script, and its tooltip after the action", async () => {
  show(queued("#1", "#2"), page);
  await settle();
  expect(agent.snapshot().map((each) => each.label)).toContain("Remove #2 from the queue");
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
  find("button", "Remove #2 from the queue").focus();
  await vi.waitFor(() => expect(find('[role="tooltip"][data-open]').textContent).toBe("Remove"));
});

test("a launch without a script can be canceled without offering Stop", async () => {
  const current = fleet({
    accounts: [
      account("ruby", {
        presence: "waitingToOpen",
        tabId: null,
        revision: null,
        login: "offline",
        script: null,
        actions: ["close", "enqueue", "replace"],
      }),
    ],
  });
  const { orders } = show(current, page);
  await settle();
  expect(find(".account-actions").textContent).not.toMatch(/Stop|Close/);
  await act(["Cancel launch", "press"]);
  expect(find('[role="alertdialog"]').textContent).toContain("ruby won't open.");
  expect(orders).toEqual([]);
  await pressIn('[role="alertdialog"]', "Cancel launch");
  expect(orders).toEqual([
    { type: "close", target: { accountId: "ruby", accountsRevision: current.accountsRevision } },
  ]);
});

test("the last listed script can pause, resume and skip without a successor", async () => {
  const last = (paused: boolean) =>
    fleet({
      accounts: [
        account("ruby", {
          queue: { paused, waiting: [] },
          actions: paused ? ["resume_queue"] : ["skip_current", "pause_queue"],
        }),
      ],
    });
  const { orders, update } = show(last(false), page);
  await settle();
  expect(document.querySelector('.queue-actions [aria-label="Clear"]')).toBeNull();
  await act(["Pause", "press"]);
  update(last(true));
  await settle();
  await act(["Resume", "press"]);
  update(last(false));
  await settle();
  await act(["Skip", "press"]);
  expect(find('[role="alertdialog"]').textContent).toContain("Nothing else is queued.");
  await press("Skip script");
  expect(orders.map((order) => order.type)).toEqual([
    "pause_queue",
    "resume_queue",
    "skip_current",
  ]);
});

test("skipping asks first", async () => {
  const { orders } = show(queued("#1"), page);
  await settle();
  await press("Skip");
  expect(orders).toEqual([]);
  expect(find('[role="alertdialog"]').textContent).toContain("stops and #1 starts.");
  await press("Skip script");
  expect(orders).toMatchObject([{ type: "skip_current" }]);
});

test("the queue's buttons and focus stay put when it pauses and shrinks", async () => {
  const { orders, update } = show(queued("#1", "#2"), page);
  const bar = () =>
    [...document.querySelectorAll<HTMLElement>(".queue-actions button")].map((each) => [
      each.ariaLabel,
      each.ariaDisabled === "true",
    ]);
  await settle();
  expect(bar()).toEqual([
    ["Skip", false],
    ["Pause", false],
    ["Clear", false],
  ]);
  await press("Pause");
  update(
    fleet({
      accounts: [
        account("ruby", {
          queue: { paused: true, waiting: [{ id: 1, index: 0, scriptId: null, name: "#1" }] },
          actions: ["stop", "resume_queue", "remove_queued", "clear_queue"],
        }),
      ],
    }),
  );
  await settle();
  expect(bar()).toEqual([
    ["Skip", true],
    ["Resume", false],
    ["Clear", false],
  ]);
  expect(document.activeElement?.ariaLabel).toBe("Resume");
  await press("Resume");
  expect(orders).toMatchObject([{ type: "pause_queue" }, { type: "resume_queue" }]);
});

test.each(["direct", "queued"])("a %s start gets only its own inputs", async (start) => {
  serve(() => ({ ...INPUTS, fields: INPUTS.fields.slice(0, 1) }));
  const waiting = (jobId: number, revision: number) =>
    fleet({
      accounts: [
        account("ruby", {
          revision,
          status: "needsYou",
          statusLabel: "Needs you",
          script: { ...row().script, phase: "needsInput", time: null, activity: null },
          blocker: { kind: "missingInput", label: "Missing input", jobId },
          queue: {
            paused: false,
            waiting:
              start === "queued" ? [{ id: jobId, index: 0, scriptId: "hunt", name: "Hunt" }] : [],
          },
          actions: start === "queued" ? ["run", "stop", "remove_queued"] : ["replace", "stop"],
        }),
      ],
    });
  const { update, orders } = show(waiting(0, 1), page);
  const boss = () => find<HTMLInputElement>(".blocker-inputs input");
  await vi.waitFor(() => expect(boss().value).toBe(""));
  await act(["Boss", "setValue", "Binky"]);
  update(waiting(0, 2));
  await settle();
  expect(boss().value).toBe("Binky");
  update(waiting(1, 3));
  await vi.waitFor(() => expect(boss().value).toBe(""));
  await act(["Boss", "setValue", "Nulgath"]);
  update(waiting(1, 4));
  await settle();
  await press("Run with these inputs");
  expect(orders).toEqual([
    {
      type: "answer_inputs",
      tabId: 1,
      revision: 4,
      jobId: 1,
      scriptId: "hunt",
      values: { boss: "Nulgath" },
    },
  ]);
});

test("stopping says that a playing queue pauses", async () => {
  show(queued("#1"), page);
  await settle();
  await press("Stop");
  expect(find('[role="alertdialog"]').textContent).toContain("its queue pauses");
});

test("a moved queued script keeps focus, even once it can't move further", async () => {
  const { orders, update } = show(queued("#1", "#2", "#3"), page);
  await settle();
  const up = find("button", "Move #2 up");
  up.focus();
  up.click();
  update(queued("#2", "#1", "#3"));
  await settle();
  expect(up.ariaDisabled).toBe("true");
  expect(document.activeElement).toBe(up);

  const last = find("button", "Remove #3 from the queue");
  last.focus();
  last.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", altKey: true, bubbles: true }));
  update(queued("#2", "#3", "#1"));
  await settle();
  expect(document.activeElement).toBe(last);
  expect(orders).toMatchObject([
    { type: "move_queued", jobId: 2, toIndex: 0 },
    { type: "move_queued", jobId: 3, toIndex: 1 },
  ]);
});

test("an account's facts are labeled, and unknown ones are left out", async () => {
  const facts = () =>
    [...document.querySelectorAll("dt")].map((label) => [
      label.textContent,
      ...[...(label.nextElementSibling?.children ?? [])].map((part) => part.textContent),
    ]);
  const { update } = show(fleet({ accounts: [account("ruby")] }), page);
  await settle();
  expect(facts()).toEqual([
    ["Server", "Artix"],
    ["Map", "battleon", "Enter"],
    ["Class", "Rogue", "level 80"],
    ["Script", "Hunt", "<1m · Killing"],
  ]);

  const script = {
    id: "hunt",
    name: "Hunt",
    path: "scripts/hunt.ts",
    phase: "needsInput",
    activity: null,
    time: null,
  };
  const place = { server: "Artix", area: null, cell: null };
  const character = { class: null, level: 80 };
  update(fleet({ accounts: [account("ruby", { place, character, script })] }));
  await settle();
  expect(facts()).toEqual([
    ["Server", "Artix"],
    ["Script", "Hunt"],
  ]);

  update(fleet({ accounts: [account("ruby", { place: null, character: null, script: null })] }));
  await settle();
  expect(facts()).toEqual([]);
});

test("closing an account keeps the last script's outcome beside its name", async () => {
  const { update } = show(fleet({ accounts: [account("ruby")] }), page);
  await settle();
  const closed = {
    presence: "closed",
    status: "offline",
    statusLabel: "Offline",
    login: "offline",
    tabId: null,
    revision: null,
    place: null,
    character: null,
    actions: ["launch", "run", "enqueue"],
  };
  for (const phase of ["finished", "stopped", "failed"]) {
    const script = {
      ...row().script,
      phase,
      activity: null,
      time: { kind: "ended", at: -6 * 60_000 },
    };
    update(fleet({ accounts: [account("ruby", { ...closed, script })] }));
    await settle();
    expect(find(".account-title .status").textContent).toBe("Offline");
    expect(find(".fact-value").textContent).toBe("Hunt");
    expect(find(".fact-note").textContent).toBe(`${phase} 6m ago`);
  }
  const queued = {
    ...closed,
    presence: "waitingToOpen",
    status: "starting",
    statusLabel: "Starting",
    script: { ...row().script, phase: "queued", activity: null, time: null },
  };
  update(fleet({ accounts: [account("ruby", queued)] }));
  await settle();
  expect(find(".account-title .status").textContent).toBe("Starting");
  expect(find(".fact-value").textContent).toBe("Hunt");
  expect(document.querySelector(".fact-note")).toBeNull();
});

test("a script's name opens its full name and path", async () => {
  show(fleet({ accounts: [account("ruby")] }), page);
  await settle();
  const name = find("button", "Hunt");
  expect(document.querySelector('[role="dialog"]')).toBeNull();

  name.click();
  await settle();
  const panel = find('[role="dialog"]');
  expect(panel.textContent).toBe("Huntscripts/hunt.ts");

  panel.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  await settle();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(document.activeElement).toBe(name);
});

test("an action that goes away leaves focus on the heading", async () => {
  const { update } = show(fleet({ accounts: [account("ruby")] }), page);
  await settle();
  find("button", "Stop").focus();
  update(fleet({ accounts: [account("ruby", { actions: ["close"] })] }));
  await settle();
  expect(document.activeElement?.id).toBe("pane-title");
});

test("closing a dialog returns focus to what had it, or to the heading", async () => {
  const [open, setOpen] = createSignal(false);
  show(fleet({ accounts: [account("ruby")] }), (list) => (
    <>
      {page(list)}
      <Show when={open()}>{dialog()}</Show>
    </>
  ));
  await settle();
  const opener = find("button", "Stop");
  opener.focus();
  setOpen(true);
  await settle();
  find("button", "Run script").focus();
  setOpen(false);
  await settle();
  expect(document.activeElement).toBe(opener);

  opener.blur();
  setOpen(true);
  await settle();
  setOpen(false);
  await settle();
  expect(document.activeElement?.id).toBe("pane-title");
});

test("an update that removes nothing leaves focus alone", async () => {
  const { update } = show(queued("#1", "#2"), page);
  await settle();
  const stop = find("button", "Stop");
  stop.focus();
  update(queued("#1"));
  await settle();
  expect(document.activeElement).toBe(stop);
});

const start = { type: "start_setup", setupId: DAILY, name: "Daily" };

const daily = (over: Record<string, unknown> = {}, rest: Record<string, unknown> = {}) =>
  fleet({
    accounts: [account("ruby"), account("onyx"), account("jade")],
    setups: [setup({ members: ["ruby", "onyx"], stoppable: true, ...over })],
    ...rest,
  });

const overview = (list: Fleet) => () => (
  <Overview
    scope={{ kind: "setup", id: only(list.setups).id }}
    filter={null}
    onFilter={() => {}}
    onBack={() => {}}
    onRun={() => {}}
    onEditSetup={() => {}}
  />
);

async function press(name: string) {
  const button = find("button", name);
  button.focus();
  button.click();
  await settle();
}

const busy = (confirm: string, ...names: string[]) => ({
  kind: "refused" as const,
  status: 409,
  error: "Some accounts already have scripts.",
  names,
  confirm,
});

const asking = () => document.querySelector('[role="alertdialog"]');

test("a setup starts right away and stops once confirmed", async () => {
  const current = daily();
  const { orders, reported } = show(current, overview(current));
  await settle();
  await press("Start");
  await press("Stop");
  const dialog = asking();
  expect(dialog?.textContent).toContain("Stop Daily?");
  expect(orders).toEqual([start]);
  await press("Stop setup");
  expect(asking()).toBeNull();
  expect(dialog?.textContent).toContain("Stop Daily?");
  expect(dialog?.textContent).toContain("Stop setup");
  expect(orders.slice(1)).toEqual([{ type: "stop_setup", setupId: DAILY, name: "Daily" }]);
  expect(reported).toEqual([{ kind: "ok", setupId: null }]);
});

test("a confirmation stays open when a phone is turned upright", async () => {
  const media = new EventTarget();
  let upright = false;
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() {
      return upright && query === "(max-width: 600px)";
    },
    addEventListener: media.addEventListener.bind(media),
    removeEventListener: media.removeEventListener.bind(media),
  }));
  await openDashboard(`/setup/${DAILY}`, daily());
  await press("Stop");
  upright = true;
  media.dispatchEvent(new Event("change"));
  await settle();
  find(".crumb", "Setups");
  expect(asking()?.textContent).toContain("Stop Daily?");
});

test("a setup with nothing to stop, run or run on says what it needs", async () => {
  const current = daily({ steps: [], members: [], stoppable: false });
  const { orders, update } = show(current, overview(current));
  await settle();
  const needs = async (reason: string) => {
    await press("Start");
    expect(find("button", "Start").ariaDisabled).toBe("true");
    expect(described(find("button", "Start"))).toContain(reason);
  };
  expect([...document.querySelectorAll("button")].map((each) => each.textContent)).not.toContain(
    "Stop",
  );
  await needs("Add a script to this setup first");
  update(daily({ members: [] }));
  await settle();
  await needs("Add at least one account to this setup first");
  expect(orders).toEqual([]);
});

const buttons = () =>
  [...document.querySelectorAll(".overview button")].map((each) => each.textContent.trim());

for (const [missing, over, button] of [
  ["scripts or accounts", { steps: [], summary: null }, "Add scripts and accounts"],
  ["accounts", {}, "Add accounts"],
] as const) {
  test(`a setup with no ${missing} offers to add them in its editor`, async () => {
    const { update } = await openDashboard(
      `/setup/${DAILY}`,
      twoSetups({ setups: [setup({ members: [], ...over })] }),
    );
    expect(find(".overview").textContent).toContain(`This setup has no ${missing}.`);
    expect(buttons()).not.toContain("Add schedule");
    await press(button);
    expect(find(".setup-dialog").ariaLabel).toBe("Edit setup");
    await press("Close");
    expect(document.activeElement?.textContent).toBe(button);

    await update(twoSetups({ setups: [setup({ members: ["ruby"] })] }));
    expect(buttons()).not.toContain(button);
    expect(buttons()).toContain("Add schedule");
  });
}

test("a setup that lost its accounts keeps its schedule in reach", async () => {
  const current = daily({ members: [], planned: evening });
  show(current, overview(current));
  await settle();
  find(".schedule-trigger");
  find("button", "Add accounts");
});

test("an empty setup sends you to your Mac when Mira has no accounts to add", async () => {
  const current = daily({ members: [] }, { accounts: [] });
  show(current, overview(current));
  await settle();
  expect(find(".overview").textContent).toContain("Add accounts in Manager on your Mac.");
  expect(buttons()).not.toContain("Add accounts");
});

async function hint() {
  show(fleet(), () => (
    <Act label="Inputs" onPress={() => {}}>
      Icon
    </Act>
  ));
  await settle();
  const button = find("button", "Inputs");
  const tip = () => find('[role="tooltip"]');
  button.getBoundingClientRect = () => new DOMRect(0, 0, 28, 28);
  tip().getBoundingClientRect = () => new DOMRect(0, 32, 120, 28);
  const point = (type: string, x: number, target: Element = button) =>
    target.dispatchEvent(
      new PointerEvent(type, {
        pointerType: "mouse",
        clientX: x,
        clientY: 14,
        bubbles: type === "pointermove",
      }),
    );
  return { button, tip, point };
}

test("a hovered tooltip closes as soon as the pointer leaves its button", async () => {
  const { tip, point } = await hint();
  point("pointerenter", 14);
  await vi.waitFor(() => expect(tip().hasAttribute("data-open")).toBe(true));
  point("pointerleave", 34);
  point("pointermove", 34, document.body);
  await settle();
  expect(tip().hasAttribute("data-open")).toBe(false);
});

test("a focused tooltip stays open while the pointer passes over its button", async () => {
  const { button, tip, point } = await hint();
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
  button.focus();
  await vi.waitFor(() => expect(tip().hasAttribute("data-open")).toBe(true));
  point("pointerenter", 14);
  point("pointerleave", 34);
  point("pointermove", 34, document.body);
  await settle();
  expect(tip().hasAttribute("data-open")).toBe(true);
  button.blur();
  await settle();
  expect(tip().hasAttribute("data-open")).toBe(false);
});

test("setup actions are disabled without a tooltip while Mira is disconnected", async () => {
  const current = daily();
  const { orders } = show(current, overview(current), { kind: "retrying" });
  await settle();
  for (const name of ["Edit", "Stop", "Start"]) {
    const button = find("button", name);
    button.focus();
    await press(name);
    expect(button.ariaDisabled).toBe("true");
    expect(button.getAttribute("aria-describedby")).toBeNull();
  }
  expect(document.body.textContent).not.toContain("Available once Mira reconnects");
  expect(orders).toEqual([]);
});

for (const [name, conflicts] of [
  ["Replace script", { conflicts: "replace", confirm: "c1" }],
  ["Skip busy", { conflicts: "skip" }],
] as const) {
  test(`a busy account can be answered with ${name}`, async () => {
    const current = daily();
    const { orders, replies } = show(current, overview(current));
    await settle();
    replies.push(busy("c1", "Ruby"));
    await press("Start");
    const dialog = asking();
    expect(dialog?.textContent).toContain(
      "Ruby is busy. Replace stops it and clears its waiting queue.",
    );
    only(
      [...(dialog?.querySelectorAll("button") ?? [])].filter((each) => each.textContent === name),
    ).click();
    await settle();
    expect(orders).toEqual([start, { ...start, ...conflicts }]);
    expect(asking()).toBeNull();
    expect(dialog?.textContent).toContain("Start Daily?Ruby is busy.");
    expect(document.activeElement).toBe(find("button", "Start"));
  });
}

test("replacing asks again about newly busy accounts with the new confirmation", async () => {
  const current = daily();
  const { orders, replies, reported } = show(current, overview(current));
  await settle();
  replies.push(busy("c1", "Ruby"), busy("c2", "Ruby", "Onyx"));
  await press("Start");
  const dialog = asking();
  await press("Replace script");
  expect(asking()).toBe(dialog);
  expect(dialog?.textContent).toContain(
    "Ruby and Onyx are busy. Replace stops them and clears their waiting queues.",
  );
  expect(document.activeElement).toBe(dialog);
  expect(reported).toEqual([]);
  expect([...(dialog?.querySelectorAll("button") ?? [])].map((each) => each.textContent)).toEqual([
    "Cancel",
    "Replace scripts",
  ]);

  await press("Replace scripts");
  expect(orders).toEqual([
    start,
    { ...start, conflicts: "replace", confirm: "c1" },
    { ...start, conflicts: "replace", confirm: "c2" },
  ]);
  expect(asking()).toBeNull();
});

test("canceling a busy start sends nothing else", async () => {
  const current = daily();
  const { orders, replies } = show(current, overview(current));
  await settle();
  replies.push(busy("c1", "Ruby"));
  await press("Start");
  expect(document.activeElement).toBe(find("button", "Cancel"));
  await press("Cancel");
  expect(asking()).toBeNull();
  expect(orders).toEqual([start]);
});

test("a refused start that can't be confirmed is reported instead of asked about", async () => {
  const current = daily();
  const { replies, reported } = show(current, overview(current));
  await settle();
  const refused = [
    { ...busy("c1", "Ruby"), confirm: null },
    { ...busy("c1"), error: "The game couldn't start." },
  ];
  replies.push(...refused);
  await press("Start");
  expect(asking()).toBeNull();
  await press("Start");
  expect(asking()).toBeNull();
  expect(reported).toEqual(refused);
});

const editor = (id: Fleet["setups"][number]["id"] | null) => () => (
  <SetupDialog id={id} onClose={() => {}} onSaved={() => {}} />
);

test("the setup editor says why its actions are disabled while Mira is disconnected", async () => {
  const current = daily();
  show(current, editor(only(current.setups).id), { kind: "retrying" });
  await settle();
  expect(find('[role="dialog"]').textContent).toContain("Available once Mira reconnects");
});

test("only the run buttons say why they're disabled while Mira is disconnected", async () => {
  const { orders, connect } = show(fleet({ accounts: [account("ruby")] }), dialog);
  await settle();
  connect({ kind: "retrying" });
  await settle();
  targetRow("ruby").click();
  await settle();
  expect(why()).toBe("Running now stops the current script.");
  for (const name of ["Add to queue", "Run on 1 account"]) {
    const button = find("button", name);
    button.focus();
    await settle();
    expect(described(button).join(" ")).toContain("Available once Mira reconnects");
    button.click();
  }
  await settle();
  expect(orders).toEqual([]);
});

test("inputs that couldn't load while Mira was disconnected load once it reconnects", async () => {
  const answer = fetch;
  let up = true;
  vi.stubGlobal("fetch", (path: string) =>
    up ? answer(path) : Promise.reject(new TypeError("offline")),
  );
  const { connect } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  up = false;
  connect({ kind: "retrying" });
  await act(["Script library", "setValue", "hunt"]);
  const note = () => document.querySelector(".detail .load-note")?.textContent.trim();
  await vi.waitFor(() => expect(note()).toBe("Waiting for Mira to reconnect…"));
  up = true;
  connect(live);
  await inputsShown();
  expect(note()).toBeUndefined();
});

test("inputs still loading through a reconnect load again when that request fails", async () => {
  const answer = fetch;
  let lose: (error: Error) => void = () => {};
  vi.stubGlobal("fetch", (path: string) =>
    path.includes("/hunt/")
      ? new Promise((_, reject) => {
          lose = reject;
        })
      : answer(path),
  );
  const { connect } = show(fleet({ accounts: FOUR }), dialog);
  await settle();
  connect({ kind: "retrying" });
  await act(["Script library", "setValue", "hunt"]);
  await vi.waitFor(() => expect(document.querySelector(".detail .load-note")).not.toBeNull());
  connect(live);
  await settle();
  vi.stubGlobal("fetch", answer);
  lose(new TypeError("offline"));
  await inputsShown();
});

test("a reply that cuts off counts as losing Mira, and an unreadable one doesn't", async () => {
  const reply = (body: ReadableStream | string) =>
    vi.stubGlobal("fetch", () => Promise.resolve(new Response(body)));
  reply(
    new ReadableStream({
      start(stream) {
        stream.enqueue(new TextEncoder().encode('{"sources":'));
        stream.error(new TypeError("offline"));
      },
    }),
  );
  expect((await scripts(token, null)).kind).toBe("unreachable");
  reply("<html>");
  expect((await scripts(token, null)).kind).toBe("refused");
});

const BOOST = {
  id: "boost",
  source: 0,
  folder: "Dailies",
  name: "Daily Boost",
  description: null,
  tags: [],
  kind: "skua",
  presets: [],
};
const WITH_SKUA = {
  ...LIBRARY,
  sources: [{ id: 0, name: "Skua", kind: "skua" }],
  entries: [...LIBRARY.entries, BOOST],
};
const listedScripts = () =>
  [...document.querySelectorAll(".library-list .script-name")].map((each) => each.textContent);

test("scripts installed on the Mac join the open Run dialog without losing the search or edits", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  await act(["Kills", "setValue", "33"]);

  const answer = fetch;
  let finish = () => {};
  vi.stubGlobal("fetch", (path: string) =>
    path === "/api/v1/scripts"
      ? new Promise((resolve) => {
          finish = () => resolve(Response.json(WITH_SKUA));
        })
      : answer(path),
  );
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
  expect(document.querySelector(".library .load-note")).toBeNull();
  finish();
  await vi.waitFor(() =>
    expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold", "Daily Boost"]),
  );
  expect(scriptName()).toBe("Farm gold");
  expect(fieldValue("Kills")).toBe("33");

  await act(["Search scripts", "setValue", "ultra"]);
  serve(() => INPUTS, {
    ...WITH_SKUA,
    entries: [...WITH_SKUA.entries, { ...BOOST, id: "nulgath", name: "Ultra Nulgath" }],
  });
  update(fleet({ accounts, scriptsRevision: 3 }));
  await vi.waitFor(() => expect(listedScripts()).toEqual(["Hunt Ultra", "Ultra Nulgath"]));
  expect(searchScripts().value).toBe("ultra");
  expect(scriptName()).toBe("Hunt Ultra");
});

test("the first scripts installed on the Mac are picked in an open Run dialog", async () => {
  const accounts = [account("ruby", FREE)];
  serve(() => INPUTS, { sources: [], entries: [] });
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  expect(why()).toContain("Choose a script");

  serve(() => INPUTS, { ...WITH_SKUA, entries: [BOOST] });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(scriptName()).toBe("Daily Boost"));
});

test("removing the chosen script on the Mac leaves the choice to the person", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  expect(scriptName()).toBe("Farm gold");

  const left = LIBRARY.entries.filter(({ id }) => id !== "farm");
  serve(() => INPUTS, { ...LIBRARY, entries: left });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(why()).toContain("Choose a script"));

  serve(() => INPUTS, { ...LIBRARY, entries: [...left, BOOST] });
  update(fleet({ accounts, scriptsRevision: 3 }));
  await vi.waitFor(() => expect(listedScripts()).toEqual(["Hunt Ultra", "Daily Boost"]));
  expect(why()).toContain("Choose a script");
});

test("the Run dialog loads scripts again only when they change", async () => {
  const start = fleet({ accounts: [account("ruby", FREE)] });
  const answer = fetch;
  let loads = 0;
  vi.stubGlobal("fetch", (path: string) => {
    if (path === "/api/v1/scripts") loads += 1;
    return answer(path);
  });
  const { update } = show(start, dialog);
  await settle();
  for (const revision of [2, 3, 4]) {
    update({ ...start, revision });
    await settle();
  }
  expect(loads).toBe(1);
  update(fleet({ scriptsRevision: 2 }));
  await settle();
  expect(loads).toBe(2);
  update(fleet({ scriptsRevision: 2, instance: "restarted" }));
  await settle();
  expect(loads).toBe(3);
});

test("a script refresh that loses Mira keeps the list and finishes after reconnecting", async () => {
  const accounts = [account("ruby", FREE)];
  const { update, connect } = show(fleet({ accounts }), dialog);
  await settle();
  vi.stubGlobal("fetch", () => Promise.reject(new TypeError("offline")));
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  connect({ kind: "retrying" });
  await settle();
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
  expect(find(".library .load-note").textContent.trim()).toBe("Waiting for Mira to reconnect…");

  serve(() => INPUTS, WITH_SKUA);
  connect(live);
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
  expect(document.querySelector(".library .load-note")).toBeNull();
});

const BUSY = "Mira is busy. Try again.";
const refuseBusy = () => Promise.resolve(Response.json({ error: BUSY }, { status: 503 }));

test("a refused script refresh keeps the list and edits, and Try again finishes it", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  await act(["Kills", "setValue", "33"]);

  vi.stubGlobal("fetch", refuseBusy);
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(find(".library .load-note").textContent).toContain(BUSY));
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
  expect([scriptName(), fieldValue("Kills")]).toEqual(["Farm gold", "33"]);

  serve(() => INPUTS, WITH_SKUA);
  await press("Try again");
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
  expect(document.querySelector(".library .load-note")).toBeNull();
  expect(fieldValue("Kills")).toBe("33");
});

test("a script refresh that fails while Mira is live runs again by itself, then stops trying", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true });
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  const answer = fetch;
  let up = false;
  let loads = 0;
  vi.stubGlobal("fetch", (path: string) => {
    if (path !== "/api/v1/scripts") return answer(path);
    loads += 1;
    return up
      ? Promise.resolve(Response.json(WITH_SKUA))
      : Promise.reject(new TypeError("connection reset"));
  });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  expect(loads).toBe(1);
  expect(find(".library .load-note").textContent).toContain("Couldn't reach Mira");
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
  up = true;
  await pass(1_000);
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
  expect(document.querySelector(".library .load-note")).toBeNull();

  up = false;
  loads = 0;
  update(fleet({ accounts, scriptsRevision: 3 }));
  await settle();
  for (const wait of [1_000, 2_000, 4_000, 60_000]) await pass(wait);
  expect(loads).toBe(4);
  expect(listedScripts()).toContain("Daily Boost");
});

test("a script refresh waiting to run again holds off while Mira is disconnected", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true });
  const accounts = [account("ruby", FREE)];
  const { update, connect } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  let loads = 0;
  vi.stubGlobal("fetch", () => {
    loads += 1;
    return Promise.reject(new TypeError("connection reset"));
  });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  expect(loads).toBe(1);
  connect({ kind: "retrying" });
  await settle();
  await pass(10_000);
  expect(loads).toBe(1);

  serve(() => INPUTS, WITH_SKUA);
  connect(live);
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
});

test("closing the Run dialog cancels a script refresh waiting to run again", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true });
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  let loads = 0;
  vi.stubGlobal("fetch", () => {
    loads += 1;
    return Promise.reject(new TypeError("connection reset"));
  });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  loads = 0;
  unmount?.();
  unmount = undefined;
  await pass(10_000);
  expect(loads).toBe(0);
});

const withPresets = (...presets: { id: string; name: string }[]) => ({
  ...LIBRARY,
  entries: LIBRARY.entries.map((each) => (each.id === "farm" ? { ...each, presets } : each)),
});

test("presets saved, renamed and deleted on the Mac update the open script without losing edits", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  await act(["Kills", "setValue", "33"]);
  const kills = find<HTMLInputElement>("input[type=number]");
  kills.focus();
  let scriptsRevision = 1;
  const change = (...presets: { id: string; name: string }[]) => {
    serve(
      () => ({ ...INPUTS, presets: presets.map((each) => ({ ...ENGINEER, ...each })) }),
      withPresets(...presets),
    );
    scriptsRevision += 1;
    update(fleet({ accounts, scriptsRevision }));
  };

  change({ id: "bones", name: "Bones" });
  await vi.waitFor(() => find("button", "Presets: No preset"));
  expect(fieldValue("Kills")).toBe("33");
  expect(document.activeElement).toBe(kills);

  await choosePreset("Bones");
  expect(fieldValue("Kills")).toBe("9");
  await act(["Kills", "setValue", "44"]);
  change({ id: "bones", name: "Aura" });
  await vi.waitFor(() => find("button", "Presets: Aura"));
  expect(fieldValue("Kills")).toBe("44");
  expect(document.querySelector(".detail .load-note")).toBeNull();

  change();
  await vi.waitFor(() => find("button", "Presets: Missing preset"));
  expect(why()).toBe("");
  expect(fieldValue("Kills")).toBe("44");

  change({ id: "bones", name: "Aura" });
  await vi.waitFor(() => find("button", "Presets: Aura"));
  expect(fieldValue("Kills")).toBe("44");
});

test("changes to other scripts on the Mac don't load the open script's inputs again", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  const asked: string[] = [];
  serve(
    (path) => {
      asked.push(path);
      return INPUTS;
    },
    {
      ...WITH_SKUA,
      entries: WITH_SKUA.entries.map((each) =>
        each.id === "hunt" ? { ...each, presets: [] } : each,
      ),
    },
  );
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
  await new Promise((done) => setTimeout(done, 200));
  await settle();
  expect(asked).toEqual([]);
  await pickScript("hunt");
  await vi.waitFor(() => expect(asked).toEqual(["/api/v1/scripts/hunt/inputs"]));
});

test("inputs that can't refresh keep their edits until Try again loads them", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  await act(["Kills", "setValue", "33"]);
  const listed = withPresets({ id: "bones", name: "Bones" });
  vi.stubGlobal("fetch", (path: string) =>
    path.endsWith("/inputs") ? refuseBusy() : Promise.resolve(Response.json(listed)),
  );
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(find(".detail .load-note").textContent).toContain(BUSY));
  expect(fieldValue("Kills")).toBe("33");

  serve(() => ({ ...INPUTS, presets: [{ ...ENGINEER, id: "bones", name: "Bones" }] }), listed);
  await press("Try again");
  await vi.waitFor(() => find("button", "Presets: No preset"));
  expect(document.querySelector(".detail .load-note")).toBeNull();
  expect(fieldValue("Kills")).toBe("33");
});

for (const [edited, picked] of [
  [true, "Farm gold"],
  [false, "Daily Boost"],
] as const) {
  test(`the first match installed for a search ${edited ? "leaves an edited script chosen" : "is picked when nothing was edited"}`, async () => {
    const accounts = [account("ruby", FREE)];
    const { update, orders } = show(fleet({ accounts }), dialog);
    await settle();
    await inputsShown();
    if (edited) await act(["Kills", "setValue", "33"]);
    await act(["Search scripts", "setValue", "boost"]);
    expect(listedScripts()).toEqual([]);
    serve(() => INPUTS, WITH_SKUA);
    update(fleet({ accounts, scriptsRevision: 2 }));
    await vi.waitFor(() => expect(listedScripts()).toEqual(["Daily Boost"]));
    await inputsShown();
    expect(scriptName()).toBe(picked);
    if (!edited) return;
    expect(fieldValue("Kills")).toBe("33");
    expect(why()).toBe("Choose a script");
    await keys(searchScripts(), { key: "Enter", ctrlKey: true });
    await press("Run on 1 account");
    expect(orders).toEqual([]);

    await act(["Search scripts", "setValue", "farm"]);
    expect([scriptName(), fieldValue("Kills")]).toEqual([picked, "33"]);
    await keys(searchScripts(), { key: "Enter", ctrlKey: true });
    expect(orders).toMatchObject([{ scriptId: "farm", inputs: { values: { kills: 33 } } }]);
  });
}

const openEngineer = async () => {
  const accounts = [account("ruby", FREE)];
  const shown = show(fleet({ accounts }), dialog);
  await settle();
  await pickScript("hunt");
  await choosePreset("Engineer");
  const remove = async () => {
    serve(() => INPUTS, {
      ...LIBRARY,
      entries: LIBRARY.entries.map((each) => ({ ...each, presets: [] })),
    });
    shown.update(fleet({ accounts, scriptsRevision: 2 }));
    await vi.waitFor(() => find("button", "Presets: Missing preset"));
  };
  return { ...shown, accounts, remove };
};

test("a chosen preset deleted on the Mac before any edits blocks the run", async () => {
  const { orders, remove } = await openEngineer();
  await remove();
  expect(document.querySelector(".detail-inputs")).toBeNull();
  expect(why()).toBe("Choose another preset");
  await press("Run on 1 account");
  expect(orders).toEqual([]);

  await choosePreset("No preset");
  await inputsShown();
  expect([fieldValue("Boss"), fieldValue("Kills")]).toEqual(["", "5"]);
});

for (const next of ["Missing preset", "No preset"]) {
  test(`edits to a preset deleted on the Mac still run with ${next.toLowerCase()} chosen`, async () => {
    const { orders, remove } = await openEngineer();
    await act(["Kills", "setValue", "33"]);
    const kills = find<HTMLInputElement>("input[type=number]");
    kills.focus();
    await remove();
    expect(document.activeElement).toBe(kills);
    if (next === "No preset") await choosePreset(next);
    expect([fieldValue("Boss"), fieldValue("Kills")]).toEqual(["Ultra Engineer", "33"]);
    await press("Run on 1 account");
    expect(orders).toMatchObject([
      { inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 33 } } },
    ]);
  });
}

test("an edited preset never runs with empty overrides when inputs come back unread", async () => {
  const { accounts, orders, update } = await openEngineer();
  await act(["Kills", "setValue", "33"]);
  serve(() => ({ ...INPUTS, fields: [], unread: true, presets: [ENGINEER] }), {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) =>
      each.id === "hunt" ? { ...each, presetsRevision: 2 } : each,
    ),
  });
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(why()).toBe("Choose another preset"));
  await press("Run on 1 account");
  expect(orders).toEqual([]);
});

test("switching to No preset while a deleted preset's inputs failed to load keeps its values", async () => {
  const { orders, replies } = await openEngineer();
  await act(["Kills", "setValue", "33"]);
  const withoutPresets = {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) => ({ ...each, presets: [] })),
  };
  vi.stubGlobal("fetch", (path: string) =>
    path.endsWith("/inputs") ? refuseBusy() : Promise.resolve(Response.json(withoutPresets)),
  );
  replies.push({ ...REFUSED, status: 422, error: "Skua needs .NET." });
  await press("Run on 1 account");
  await vi.waitFor(() => expect(find(".detail .load-note").textContent).toContain(BUSY));

  await choosePreset("No preset");
  serve(() => ({ ...INPUTS, current: { boss: "Saved boss", kills: 1 } }), withoutPresets);
  await press("Try again");
  await inputsShown();
  expect([fieldValue("Boss"), fieldValue("Kills")]).toEqual(["Ultra Engineer", "33"]);
  await press("Run on 1 account");
  expect(orders[1]).toMatchObject({
    inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 33 } },
  });
});

test("edits undone before their preset is deleted on the Mac run with its values", async () => {
  const { orders, remove } = await openEngineer();
  await act(["Kills", "setValue", "33"], ["Kills", "setValue", "9"]);
  await remove();
  await press("Run on 1 account");
  expect(orders).toMatchObject([
    { inputs: { kind: "overrides", values: { boss: "Ultra Engineer", kills: 9 } } },
  ]);
});

test("a preset's new values from the Mac fill the open script around its edits", async () => {
  const { accounts, update } = await openEngineer();
  await act(["Kills", "setValue", "33"]);
  const asked: string[] = [];
  const change = (id: string, scriptsRevision: number) => {
    serve(
      (path) => {
        asked.push(path);
        return {
          ...INPUTS,
          presets: [{ ...ENGINEER, values: { boss: "Ultra Nulgath", kills: 15 } }],
        };
      },
      {
        ...LIBRARY,
        entries: LIBRARY.entries.map((each) => ({
          ...each,
          presetsRevision: each.id === id ? 7 : 0,
        })),
      },
    );
    update(fleet({ accounts, scriptsRevision }));
  };
  change("farm", 2);
  await settle();
  await new Promise((done) => setTimeout(done, 200));
  expect(asked).toEqual([]);

  change("hunt", 3);
  await vi.waitFor(() => expect(fieldValue("Boss")).toBe("Ultra Nulgath"));
  expect(fieldValue("Kills")).toBe("33");
  expect(asked).toEqual(["/api/v1/scripts/hunt/inputs"]);
});

test("a script refresh keeps the focused script and preset where they are", async () => {
  const { accounts, update } = await openEngineer();
  const row = find(".script", "Hunt Ultra");
  row.focus();
  expect(document.activeElement).toBe(row);
  const install = (scriptsRevision: number, ...presets: { id: string; name: string }[]) => {
    serve(() => ({ ...INPUTS, presets: presets.map((each) => ({ ...ENGINEER, ...each })) }), {
      ...LIBRARY,
      entries: [
        { ...BOOST, id: `boost-${scriptsRevision}`, name: `Boost ${scriptsRevision}` },
        { ...BOOST, id: "aura", folder: "Bosses", name: "Aura" },
        ...LIBRARY.entries.map((each) => (each.id === "hunt" ? { ...each, presets } : each)),
      ],
    });
    update(fleet({ accounts, scriptsRevision }));
  };
  const engineer = { id: "engineer", name: "Engineer" };
  install(2, engineer);
  await vi.waitFor(() => expect(listedScripts()).toContain("Boost 2"));
  expect(document.activeElement).toBe(row);

  find(".presets button").click();
  await settle();
  const preset = find('[role="menuitemradio"]', "Engineer");
  preset.focus();
  install(3, { id: "bones", name: "Bones" }, engineer);
  await vi.waitFor(() => find('[role="menuitemradio"]', "Bones"));
  expect(document.activeElement).toBe(preset);
});

test("a script refresh keeps the rows of an open script picker", async () => {
  const { update } = show(daily(), editor(null));
  await settle();
  await press("Add script");
  const rows = () => [...document.querySelectorAll(".script-list [role=option]")];
  const before = rows();
  expect(before).toHaveLength(2);
  serve(() => INPUTS, WITH_SKUA);
  update(daily({}, { scriptsRevision: 2 }));
  await vi.waitFor(() => expect(offered()).toEqual(["Hunt Ultra", "Farm gold", "Daily Boost"]));
  expect(before.map((row) => rows().indexOf(row))).toEqual([0, 1]);
});

test("a script refresh leaves the list where the person scrolled it", async () => {
  const accounts = [account("ruby", FREE)];
  const { update } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  const scrolled: (string | null)[] = [];
  vi.spyOn(Element.prototype, "scrollIntoView").mockImplementation(function (this: Element) {
    scrolled.push(this.textContent);
  });
  serve(() => INPUTS, WITH_SKUA);
  update(fleet({ accounts, scriptsRevision: 2 }));
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
  await settle();
  expect(scrolled).toEqual([]);
  await act(["Script library", "setValue", "hunt"]);
  expect(scrolled).toContain("Hunt Ultra");
});

test("a long library draws only the scripts near the view and the chosen one", async () => {
  const names = Array.from({ length: 1000 }, (_, i) => `Script ${String(i).padStart(3, "0")}`);
  serve(() => INPUTS, {
    sources: [],
    entries: names.map((name, i) => entry(`s${i}`, { name, folder: i < 500 ? "Bosses" : "Farms" })),
  });
  show(fleet({ accounts: FOUR, recentScript: "s700" }), dialog);
  await settle();
  expect(scriptName()).toBe("Script 700");
  const chosen = find(".script", "Script 700");
  expect([chosen.ariaSelected, chosen.ariaPosInSet, chosen.ariaSetSize]).toEqual([
    "true",
    "701",
    "1000",
  ]);
  expect(chosen.style.top).toBe(`${2 * 28 + 700 * 30}px`);
  expect(described(chosen.parentElement ?? chosen)).toEqual([undefined]);
  expect(document.querySelectorAll(".script").length).toBeLessThan(40);

  chosen.focus();
  await keys(chosen, { key: "End" });
  expect(document.activeElement).toBe(find(".script", "Script 999"));
  await keys(find(".script", "Script 999"), { key: "Home" });
  expect(document.activeElement).toBe(find(".script", "Script 000"));
  expect(scriptName()).toBe("Script 000");
  expect(document.querySelectorAll(".script").length).toBeLessThan(40);

  await act(["Search scripts", "setValue", "100"]);
  expect(listedScripts()).toEqual(["Script 100"]);
});

test.each([
  {
    list: "the Run dialog",
    rowPx: 30,
    options: ".library-list [role=option]",
    open: async () => {
      show(fleet({ accounts: FOUR, recentScript: "s0" }), dialog);
      await settle();
    },
  },
  {
    list: "the setup editor",
    rowPx: 28,
    options: ".script-list [role=option]",
    open: async () => {
      show(daily(), editor(null));
      await settle();
      await press("Add script");
    },
  },
])(
  "scrolling or resizing the scripts in $list draws the ones that come into view",
  async (view) => {
    const watching: { target: Element; resized: ResizeObserverCallback; by: ResizeObserver }[] = [];
    vi.stubGlobal(
      "ResizeObserver",
      class {
        resized: ResizeObserverCallback;
        constructor(resized: ResizeObserverCallback) {
          this.resized = resized;
        }
        observe(target: Element) {
          watching.push({ target, resized: this.resized, by: this });
        }
        unobserve() {}
        disconnect() {}
      },
    );
    const height = vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(300);
    serve(() => INPUTS, {
      sources: [],
      entries: Array.from({ length: 1000 }, (_, i) =>
        entry(`s${i}`, { name: `${i}`, folder: null }),
      ),
    });
    await view.open();
    const rows = () => [...document.querySelectorAll<HTMLElement>(view.options)];
    const scroller = only(rows().slice(0, 1)).closest<HTMLElement>(".scroller-view");
    if (scroller === null) throw new Error("the scripts don't scroll");
    const resize = async (px: number) => {
      height.mockReturnValue(px);
      for (const { target, resized, by } of watching) if (target === scroller) resized([], by);
      await settle();
    };
    const drawn = () => rows().map(({ textContent }) => Number(textContent));

    expect(drawn()).toEqual(expect.arrayContaining([0, 9]));
    expect(drawn()).not.toContain(500);

    scroller.scrollTop = 500 * view.rowPx;
    scroller.dispatchEvent(new Event("scroll"));
    await settle();
    expect(drawn()).toEqual(expect.arrayContaining([0, 500, 509]));
    expect(drawn()).not.toContain(9);
    expect(drawn()).not.toContain(529);
    expect(rows().find(({ textContent }) => textContent === "500")?.style.top).toBe(
      `${500 * view.rowPx}px`,
    );

    await resize(900);
    expect(drawn()).toEqual(expect.arrayContaining([500, 529]));

    scroller.scrollTop = 0;
    await resize(300);
    expect(drawn()).toEqual(expect.arrayContaining([0, 9]));
    expect(drawn()).not.toContain(500);
  },
);

test("pointing at Run loads the scripts, and opening it again shows them while it checks", async () => {
  const [open, setOpen] = createSignal(false);
  let loads = 0;
  let answer = () => Promise.resolve(Response.json(LIBRARY, { headers: { ETag: '"one"' } }));
  vi.stubGlobal("fetch", (path: string) => {
    if (path.endsWith("/inputs")) return Promise.resolve(Response.json(INPUTS));
    loads += 1;
    return answer();
  });
  show(fleet({ accounts: FOUR }), () => (
    <>
      <Act onPress={() => setOpen(true)} opensScripts>
        Run…
      </Act>
      <Show when={open()}>{dialog()}</Show>
    </>
  ));
  await settle();
  expect(loads).toBe(0);
  const run = find("button", "Run…");
  run.dispatchEvent(new PointerEvent("pointerenter"));
  run.focus();
  await settle();
  expect(loads).toBe(1);

  let finish = () => {};
  answer = () =>
    new Promise((resolve) => {
      finish = () => resolve(new Response(null, { status: 304 }));
    });
  run.click();
  await settle();
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
  expect(loads).toBe(2);
  finish();
  await settle();
  expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]);
});

test("a dialog waits for the current scripts instead of showing an older list", async () => {
  const [open, setOpen] = createSignal(false);
  const { update } = show(fleet({ accounts: FOUR }), () => (
    <>
      <Act onPress={() => setOpen(true)} opensScripts>
        Run…
      </Act>
      <Show when={open()}>{dialog()}</Show>
    </>
  ));
  const run = find("button", "Run…");
  run.focus();
  await settle();
  let finish = () => {};
  vi.stubGlobal("fetch", (path: string) =>
    path.endsWith("/inputs")
      ? Promise.resolve(Response.json(INPUTS))
      : new Promise((resolve) => {
          finish = () => resolve(Response.json(WITH_SKUA));
        }),
  );
  update(fleet({ accounts: FOUR, scriptsRevision: 2, recentScript: "boost" }));
  await settle();
  run.click();
  await settle();
  expect(listedScripts()).toEqual([]);
  finish();
  await vi.waitFor(() => expect(scriptName()).toBe("Daily Boost"));
});

test("a dialog opened without Mira asks for the scripts once it's back", async () => {
  let loads = 0;
  const answer = fetch;
  vi.stubGlobal("fetch", (path: string) => {
    if (path === "/api/v1/scripts") loads += 1;
    return answer(path);
  });
  const { connect } = show(fleet({ accounts: FOUR }), dialog, { kind: "retrying" });
  await settle();
  expect(loads).toBe(0);
  expect(find(".library").textContent).toContain("Waiting for Mira to reconnect…");
  connect(live);
  await vi.waitFor(() => expect(listedScripts()).toEqual(["Hunt Ultra", "Farm gold"]));
  expect(loads).toBe(1);
});

test("a script refresh that fails after Mira is already back runs again", async () => {
  const accounts = [account("ruby", FREE)];
  const { update, connect } = show(fleet({ accounts }), dialog);
  await settle();
  await inputsShown();
  let lose: (error: Error) => void = () => {};
  vi.stubGlobal(
    "fetch",
    () =>
      new Promise((_, reject) => {
        lose = reject;
      }),
  );
  update(fleet({ accounts, scriptsRevision: 2 }));
  await settle();
  connect({ kind: "retrying" });
  await settle();
  connect({ ...live });
  await settle();
  serve(() => INPUTS, WITH_SKUA);
  lose(new TypeError("offline"));
  await vi.waitFor(() => expect(listedScripts()).toContain("Daily Boost"));
});

test("only the current server and offline servers can't be picked", async () => {
  const server = { players: 5, capacity: 10, online: true, members: false, pingMs: null };
  const current = fleet({
    accounts: [account("ruby", { place: { server: "artix", area: null, cell: null } })],
  });
  const { orders, setServers } = show(current, (list) => <ServerPicker members={list()} />);
  setServers({
    stream: live,
    status: "done",
    canCheck: false,
    servers: [
      { ...server, name: "Artix", pingMs: 42 },
      { ...server, name: "Safiria", members: true, pingMs: 118 },
      { ...server, name: "Galanoth", players: 10, pingMs: 236 },
      { ...server, name: "Yokai" },
      { ...server, name: "Yorumi", players: 0, online: false },
    ],
  });
  await settle();
  const rows = [...document.querySelectorAll<HTMLElement>(".server")];
  expect(rows.map((row) => [row.textContent, row.ariaDisabled])).toEqual([
    ["ArtixCurrent542 ms", "true"],
    ["SafiriaMembers5118 ms", null],
    ["GalanothFull236 ms", null],
    ["Yokai5", null],
    ["YorumiOffline", "true"],
  ]);
  expect(rows[0]?.ariaCurrent).toBe("true");
  const bars = [...document.querySelectorAll<HTMLElement>(".signal")];
  expect(bars.map((bar) => bar.dataset["level"])).toEqual(["3", "2", "1", "0", "0"]);

  for (const row of rows) {
    row.click();
    await settle();
  }
  expect(orders.map((order) => order.type === "select_server" && order.server)).toEqual([
    "Safiria",
    "Galanoth",
    "Yokai",
  ]);
});

const stepNames = () =>
  [...document.querySelectorAll(".step-row")].map((row) =>
    row.querySelector(".step-script")?.textContent.trim(),
  );

async function type(input: HTMLInputElement, value: string) {
  input.value = value;
  input.dispatchEvent(new InputEvent("input", { bubbles: true }));
  await settle();
}

const name = (value: string) => type(find<HTMLInputElement>("input", "Setup name"), value);

const offered = () =>
  [...document.querySelectorAll<HTMLElement>(".script-list [role=option]:not([hidden])")].map(
    (option) => option.textContent.trim(),
  );

async function pickFrom(opener: string, script: string) {
  await press(opener);
  find(".script-list [role=option]", script).click();
  await settle();
}

async function keys(element: HTMLElement, ...pressed: KeyboardEventInit[]) {
  for (const init of pressed) {
    element.dispatchEvent(
      new KeyboardEvent("keydown", { ...init, bubbles: true, cancelable: true }),
    );
    await settle();
  }
}

test("a new setup saves its scripts in order with the accounts picked", async () => {
  const { orders } = show(daily(), editor(null));
  await settle();
  expect(document.activeElement).toBe(find("input", "Setup name"));
  await press("Create setup");
  expect(described(find("button", "Create setup"))).toContain("Name the setup");
  await name("Farm");
  await pickFrom("Add script", "Farm gold");
  expect(document.activeElement).toBe(find("button", "Add script"));
  await pickFrom("Add script", "Hunt Ultra");
  await pickFrom("Add script", "Hunt Ultra");
  expect(stepNames()).toEqual(["Farm gold", "Hunt Ultra", "Hunt Ultra"]);
  await act(
    ["Step 2 presets", "setValue", "engineer"],
    ["Accounts", "setValue", ["account:jade", "account:ruby"]],
  );

  const farm = find("button", "Step 1 script");
  farm.focus();
  await keys(farm, { key: "ArrowDown", altKey: true });
  expect(stepNames()).toEqual(["Hunt Ultra", "Farm gold", "Hunt Ultra"]);
  expect(document.activeElement).toBe(farm);
  expect(farm.ariaLabel).toBe("Step 2 script");
  expect(farm.ariaExpanded).toBe("false");

  const grip = find("button", "Reorder step 2");
  grip.focus();
  await keys(grip, { key: " " }, { key: "ArrowDown" }, { key: " " });
  expect(stepNames()).toEqual(["Hunt Ultra", "Hunt Ultra", "Farm gold"]);
  expect(document.activeElement).toBe(find("button", "Reorder step 3"));

  await press("Remove step 2");
  expect(document.activeElement).toBe(find("button", "Remove step 2"));
  await act(["Accounts", "setValue", ["account:ruby"]]);
  await press("Create setup");
  expect(orders).toEqual([
    {
      type: "create_setup",
      accountsRevision: 3,
      setup: {
        name: "Farm",
        steps: [
          { scriptId: "hunt", presetId: "engineer" },
          { scriptId: "farm", presetId: null },
        ],
        members: ["ruby"],
        launch: { grid: false, newWindow: false },
      },
    },
  ]);
});

test("adding a script searches names and folders like the Run dialog", async () => {
  show(daily(), editor(null));
  await settle();
  await press("Add script");
  expect(offered()).toEqual(["Hunt Ultra", "Farm gold"]);
  const search = find<HTMLInputElement>(".script-list:not([hidden]) input", "Search scripts");
  await type(search, "bosses gold");
  expect(offered()).toEqual(["Farm gold"]);
  await type(search, "void");
  expect(offered()).toEqual([]);
  expect(find(".script-list:not([hidden]) .empty").textContent).toBe("No scripts match.");
});

test("scripts installed on the Mac join an open setup picker without losing the search or draft", async () => {
  const current = daily();
  const { update } = show(current, editor(only(current.setups).id));
  await settle();
  await name("Dailies");
  await press("Add script");
  const search = () => find<HTMLInputElement>(".script-list:not([hidden]) input", "Search scripts");
  await type(search(), "daily");
  search().focus();
  expect(offered()).toEqual([]);

  serve(() => INPUTS, WITH_SKUA);
  update(daily({}, { scriptsRevision: 2 }));
  await vi.waitFor(() => expect(offered()).toEqual(["Daily Boost"]));
  expect(find("button", "Add script").ariaExpanded).toBe("true");
  expect(search().value).toBe("daily");
  expect(document.activeElement).toBe(search());
  expect(find<HTMLInputElement>("input", "Setup name").value).toBe("Dailies");

  find(".script-list [role=option]", "Daily Boost").click();
  await settle();
  expect(stepNames()).toEqual(["Hunt Ultra", "Daily Boost"]);
});

test("a preset saved on the Mac joins the setup's step", async () => {
  const current = daily();
  const { update } = show(current, editor(only(current.setups).id));
  await settle();
  await pickFrom("Step 1 script", "Farm gold");
  expect(document.querySelectorAll(".step-row .presets")).toHaveLength(0);
  serve(() => INPUTS, {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) => ({
      ...each,
      presets: [{ id: "bones", name: "Bones" }],
    })),
  });
  update(daily({}, { scriptsRevision: 2 }));
  await vi.waitFor(() => find("button", "Step 1 presets: No preset"));
  expect(stepNames()).toEqual(["Farm gold"]);
});

test("a refused script refresh keeps the setup picker's list and draft until Try again", async () => {
  const current = daily();
  const { update } = show(current, editor(only(current.setups).id));
  await settle();
  await name("Dailies");
  vi.stubGlobal("fetch", refuseBusy);
  update(daily({}, { scriptsRevision: 2 }));
  await vi.waitFor(() =>
    expect(find(".steps .load-note").textContent).toContain("Couldn't load scripts"),
  );
  expect(described(find("button", "Try again"))).toEqual([BUSY]);
  await press("Add script");
  expect(offered()).toEqual(["Hunt Ultra", "Farm gold"]);
  await press("Add script");

  serve(() => INPUTS, WITH_SKUA);
  await press("Try again");
  await vi.waitFor(() => expect(document.querySelector(".steps .load-note")).toBeNull());
  await press("Add script");
  expect(offered()).toContain("Daily Boost");
  expect(find<HTMLInputElement>("input", "Setup name").value).toBe("Dailies");
});

test("a step's script that disappears from the Mac and returns keeps its preset", async () => {
  const steps = [step("hunt", "Hunt Ultra", { presetId: "engineer", presetName: "Engineer" })];
  const current = daily({ steps });
  const { orders, update } = show(current, editor(only(current.setups).id));
  await settle();
  serve(() => INPUTS, {
    ...LIBRARY,
    entries: LIBRARY.entries.filter(({ id }) => id !== "hunt"),
  });
  update(daily({ steps }, { scriptsRevision: 2 }));
  await vi.waitFor(() => expect(stepNames()).toEqual(["Hunt UltraMissing"]));

  serve(() => INPUTS, LIBRARY);
  update(daily({ steps }, { scriptsRevision: 3 }));
  await vi.waitFor(() => expect(stepNames()).toEqual(["Hunt Ultra"]));
  await press("Save");
  expect(orders).toMatchObject([
    { setup: { steps: [{ scriptId: "hunt", presetId: "engineer" }] } },
  ]);
});

test("a step follows its script to a new ID, and an edited step keeps the script picked for it", async () => {
  const saved = (hunt: string | null) => ({
    steps: [step(hunt, "Hunt Ultra"), step(hunt, "Hunt Ultra")],
  });
  const current = daily(saved("hunt"));
  const { orders, update } = show(current, editor(only(current.setups).id));
  await settle();
  await pickFrom("Step 2 script", "Farm gold");
  await act(["Step 1 presets", "setValue", "engineer"]);

  update(daily(saved(null)));
  await settle();
  expect(stepNames()).toEqual(["Hunt Ultra", "Farm gold"]);
  serve(() => INPUTS, {
    ...LIBRARY,
    entries: LIBRARY.entries.map((each) =>
      each.id === "hunt" ? { ...each, id: "hunt-v2" } : each,
    ),
  });
  update(daily(saved("hunt-v2"), { scriptsRevision: 2 }));
  await settle();
  await press("Add script");
  await vi.waitFor(() => expect(offered()).toEqual(["Hunt Ultra", "Farm gold"]));
  await press("Add script");
  expect(stepNames()).toEqual(["Hunt Ultra", "Farm gold"]);
  await press("Save");
  expect(orders).toMatchObject([
    {
      setup: {
        steps: [
          { scriptId: "hunt-v2", presetId: "engineer" },
          { scriptId: "farm", presetId: null },
        ],
      },
    },
  ]);
});

test("a step shows its presets only while its script has some", async () => {
  const current = daily();
  show(current, editor(only(current.setups).id));
  await settle();
  expect(find("button", "Step 1 presets: No preset")).toBeTruthy();
  await pickFrom("Step 1 script", "Farm gold");
  expect(stepNames()).toEqual(["Farm gold"]);
  expect(document.querySelectorAll(".step-row .presets")).toHaveLength(0);
});

test("a step whose preset was deleted says so", async () => {
  const current = daily({ steps: [step("hunt", "Hunt Ultra", { presetId: "old" })] });
  show(current, editor(only(current.setups).id));
  await settle();
  expect(find("button", "Step 1 presets: Missing preset")).toBeTruthy();
});

const threeSteps = () =>
  daily({
    steps: [step("hunt", "Hunt Ultra"), step("farm", "Farm gold"), step("hunt", "Hunt Ultra")],
  });

test("Alt and an arrow keep moving the same step", async () => {
  const current = threeSteps();
  show(current, editor(only(current.setups).id));
  await settle();
  const farm = find("button", "Step 2 script");
  farm.focus();
  await keys(farm, { key: "ArrowDown", altKey: true });
  expect(stepNames()).toEqual(["Hunt Ultra", "Hunt Ultra", "Farm gold"]);
  await keys(farm, { key: "ArrowUp", altKey: true });
  expect(document.activeElement).toBe(farm);
  await keys(farm, { key: "ArrowUp", altKey: true });
  expect(stepNames()).toEqual(["Farm gold", "Hunt Ultra", "Hunt Ultra"]);
  expect(document.activeElement).toBe(farm);
});

test("Alt and an arrow leave the steps alone while a step's list is open", async () => {
  const current = threeSteps();
  show(current, editor(only(current.setups).id));
  await settle();
  const before = stepNames();
  await press("Step 2 script");
  await keys(find(".script-list:not([hidden]) input", "Search scripts"), {
    key: "ArrowUp",
    altKey: true,
  });
  expect(stepNames()).toEqual(before);
  await press("Step 1 presets: No preset");
  await keys(find("[role=menuitemradio]", "No preset"), { key: "ArrowDown", altKey: true });
  expect(stepNames()).toEqual(before);
});

test("saving with a step picked up keeps the order on screen", async () => {
  const current = threeSteps();
  const { orders } = show(current, editor(only(current.setups).id));
  await settle();
  const grip = find("button", "Reorder step 2");
  grip.focus();
  await keys(grip, { key: " " }, { key: "ArrowUp" });
  expect(stepNames()).toEqual(["Farm gold", "Hunt Ultra", "Hunt Ultra"]);
  find("button", "Save").focus();
  await settle();
  await press("Save");
  expect(orders).toMatchObject([
    { setup: { steps: [{ scriptId: "farm" }, { scriptId: "hunt" }, { scriptId: "hunt" }] } },
  ]);
});

test("clearing a deleted preset leaves focus on the step's script", async () => {
  const current = daily({ steps: [step("farm", "Farm gold", { presetId: "old" })] });
  show(current, editor(only(current.setups).id));
  await settle();
  const menu = find("button", "Step 1 presets: Missing preset");
  menu.focus();
  await press("Step 1 presets: Missing preset");
  find("[role=menuitemradio]", "No preset").click();
  await settle();
  expect(document.querySelectorAll(".step-row .presets")).toHaveLength(0);
  expect(document.activeElement).toBe(find("button", "Step 1 script"));
});

test("a lone step can't move and removing it leaves focus on Add script", async () => {
  const current = daily();
  show(current, editor(only(current.setups).id));
  await settle();
  expect(stepNames()).toEqual(["Hunt Ultra"]);
  expect(document.querySelectorAll("[aria-label^='Reorder step']")).toHaveLength(0);
  const script = find("button", "Step 1 script");
  script.focus();
  await keys(script, { key: "ArrowDown", altKey: true });
  expect(script.ariaExpanded).toBe("true");
  await keys(find(".script-list:not([hidden]) input", "Search scripts"), { key: "Escape" });
  await press("Remove step 1");
  expect(stepNames()).toEqual([]);
  expect(document.activeElement).toBe(find("button", "Add script"));
});

test("Enter in the name saves the setup once it can be saved", async () => {
  const { orders } = show(daily(), editor(null));
  await settle();
  const submit = () => {
    find<HTMLFormElement>(".setup-dialog form").requestSubmit();
    return settle();
  };
  await submit();
  expect(orders).toEqual([]);
  await name("Farm");
  await submit();
  expect(orders).toMatchObject([{ type: "create_setup", setup: { name: "Farm" } }]);
});

test("a script Mira hasn't found yet fills in without losing edits", async () => {
  const saved = (scriptId: string | null) =>
    daily({ steps: [step(scriptId, "Hunt Ultra"), step("farm", "Farm gold")] });
  const current = saved(null);
  const { orders, update } = show(current, editor(only(current.setups).id));
  await settle();
  expect(stepNames()).toEqual(["Hunt UltraMissing", "Farm gold"]);
  expect(find("button", "Step 1 script").ariaInvalid).toBe("true");
  expect(find("button", "Step 2 script").ariaInvalid).toBe("false");
  await name("Dailies");
  await keys(find("button", "Step 1 script"), { key: "ArrowDown", altKey: true });
  await press("Save");
  expect(described(find("button", "Save"))).toContain("Replace missing scripts before saving");

  update(saved("hunt"));
  await settle();
  expect(stepNames()).toEqual(["Farm gold", "Hunt Ultra"]);
  expect(find("button", "Step 2 script").ariaInvalid).toBe("false");
  await press("Save");
  expect(orders).toEqual([
    {
      type: "update_setup",
      setupId: DAILY,
      accountsRevision: 3,
      setup: {
        name: "Dailies",
        steps: [
          { scriptId: "farm", presetId: null },
          { scriptId: "hunt", presetId: null },
        ],
        members: ["ruby", "onyx"],
        launch: { grid: false, newWindow: false },
      },
    },
  ]);
});

const BOSS = FARM;
const evening = {
  trigger: { at: "18:30:00", days: ["Mon"] },
  next: null,
  last: null,
};

const twoSetups = (over: Record<string, unknown> = {}) =>
  fleet({
    accounts: [account("ruby")],
    setups: [
      setup({ id: BOSS, name: "Boss", members: ["ruby"], planned: evening }),
      setup({ members: ["ruby"] }),
    ],
    ...over,
  });

const accepted = () => new Response(null, { status: 204 });
const refused = () => Response.json({ error: "Accounts changed." }, { status: 409 });

async function openDashboard(
  path: string,
  start = twoSetups(),
  libraries: readonly unknown[] = [LIBRARY],
  directory: Servers = SERVERS,
) {
  const commands: { body: unknown; answer: (response: Response) => Promise<void> }[] = [];
  let requests = 0;
  const receive = (body: unknown) =>
    new Promise<Response>((resolve) => {
      commands.push({
        body,
        answer: async (response) => {
          resolve(response);
          await settle();
        },
      });
    });
  let events = new TransformStream<string, string>();
  let writer = events.writable.getWriter();
  const emit = (event: string, data: unknown) =>
    writer.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
  let libraryIndex = 0;
  const serve = (path: string, init?: RequestInit) => {
    if (path === "/api/v1/events") {
      const opened = writer;
      init?.signal?.addEventListener(
        "abort",
        () => {
          void opened.abort();
        },
        { once: true },
      );
      return Promise.resolve(new Response(events.readable.pipeThrough(new TextEncoderStream())));
    }
    if (path === "/api/v1/events/follow") return Promise.resolve(accepted());
    if (!path.startsWith("/api/v1/commands")) {
      const current = libraries[Math.min(libraryIndex, libraries.length - 1)] ?? LIBRARY;
      libraryIndex += 1;
      return Promise.resolve(Response.json(current));
    }
    requests += 1;
    const body = JSON.parse(String(init?.body));
    if (path === "/api/v1/commands") return receive(body);
    const { instance, commands: orders }: { instance: string; commands: object[] } = body;
    return Promise.all(orders.map((order) => receive({ instance, ...order }))).then(
      async (answers) =>
        Response.json(
          await Promise.all(
            answers.map(async (each) => ({
              status: each.status,
              body: each.status === 204 ? null : await each.json(),
            })),
          ),
        ),
    );
  };
  vi.stubGlobal("fetch", serve);
  history.replaceState(null, "", path);
  const root = document.body.appendChild(document.createElement("div"));
  unmount = render(() => <Dashboard session={{ token }} onSignedOut={() => {}} />, root);
  void emit("hello", { api: API, instance: start.instance, streamId: live.streamId, time: 40 });
  void emit("servers", directory);
  const update = async (next: Fleet) => {
    void emit("fleet", next);
    await settle();
  };
  await update(start);
  await vi.waitFor(() => find("h1"));
  const drop = async () => {
    vi.stubGlobal("fetch", () => Promise.reject(new TypeError("offline")));
    await writer.close();
    await settle();
  };
  const restore = (instance: string = start.instance) => {
    events = new TransformStream<string, string>();
    writer = events.writable.getWriter();
    vi.stubGlobal("fetch", serve);
    void emit("hello", { api: API, instance, streamId: "restored", time: 40 });
  };
  return { commands, requests: () => requests, update, emit, drop, restore };
}

const heading = () => find("h1").textContent;

async function goTo(setupName: string) {
  find(".sidebar .setup-name", setupName).click();
  await vi.waitFor(() => expect(heading()).toBe(setupName));
  await settle();
}

async function goBack(setupName: string) {
  history.back();
  await vi.waitFor(() => expect(heading()).toBe(setupName));
  await settle();
}

const schedule = () => document.querySelector('[role="dialog"][aria-label="Schedule"]');
const openSchedule = async () => {
  find(".schedule-trigger").click();
  await settle();
  expect(schedule()).not.toBeNull();
};

const startsAt = () =>
  [...find('[data-slot="time-input"]').querySelectorAll<HTMLElement>("[data-type]")]
    .map((part) => (part instanceof HTMLInputElement ? part.value : part.textContent))
    .join("");

test("new schedules start five minutes after refresh and save any chosen time as fixed", async () => {
  const { commands } = await openDashboard(`/setup/${DAILY}`);
  for (const at of ["21:05", "21:00", "07:15"]) {
    await openSchedule();
    expect(startsAt()).toBe("09:05 PM");
    if (at !== "21:05") await act(["Starts at", "setValue", at]);
    await press("Save");
    const { body, answer } = commands.at(-1) ?? only([]);
    expect(body).toEqual({
      instance: "instance",
      sentAt: expect.any(Number),
      type: "set_schedule",
      setupId: DAILY,
      accountsRevision: 3,
      trigger: { at: `${at}:00`, days: DAYS },
    });
    await answer(accepted());
  }
});

test("a schedule can restart interrupted scripts and switch back to replacing them", async () => {
  const { commands, update } = await openDashboard(`/setup/${BOSS}`);
  await openSchedule();
  const checkbox = () => find(".schedule [role=checkbox]");
  expect(checkbox().getAttribute("aria-checked")).toBe("false");
  await act(["Restart interrupted scripts afterward", "setChecked", true]);
  await press("Save");
  const saved = { ...evening.trigger, restartInterrupted: true };
  expect(only(commands).body).toMatchObject({ trigger: saved });
  await only(commands).answer(accepted());
  await update(
    twoSetups({
      setups: [
        setup({
          id: BOSS,
          name: "Boss",
          members: ["ruby"],
          planned: { ...evening, trigger: saved },
        }),
      ],
    }),
  );
  await openSchedule();
  expect(checkbox().getAttribute("aria-checked")).toBe("true");
  checkbox().click();
  await settle();
  expect(checkbox().getAttribute("aria-checked")).toBe("false");
  await press("Save");
  expect(commands.at(-1)?.body).toHaveProperty("trigger", evening.trigger);
});

test("a change in refresh time updates the hint and leaves the open start time alone", async () => {
  const { commands, update } = await openDashboard(`/setup/${DAILY}`);
  await openSchedule();
  await update(
    twoSetups({ clock: { zone: "Europe/London", refresh: "04:00", defaultStart: "04:05:00" } }),
  );
  expect(find(".start [role=tooltip]").textContent).toContain("4:00 AM");
  expect(startsAt()).toBe("09:05 PM");
  await press("Save");
  const { body, answer } = only(commands);
  expect(body).toMatchObject({ trigger: { at: "21:05:00", days: DAYS } });
  await answer(accepted());
  await openSchedule();
  expect(startsAt()).toBe("04:05 AM");
});

test("the refresh info button shows local and server times on new and saved schedules", async () => {
  const { commands, update } = await openDashboard(`/setup/${DAILY}`);
  const hint = () => find(".start [role=tooltip][data-open]");
  await openSchedule();
  expect(schedule()?.querySelector("[role=tooltip][data-open]")).toBeNull();
  await act(["Daily refresh time", "press"]);
  expect(hint().textContent).toMatch(/^Dailies refresh at 9:00 PM P[SD]T/);
  expect(hint().textContent).toMatch(/12:00 AM server time \(E[SD]T\)$/);
  expect(commands).toEqual([]);

  await update(
    twoSetups({ clock: { zone: "America/New_York", refresh: "00:00", defaultStart: "00:05:00" } }),
  );
  expect(hint().textContent).toMatch(/^Dailies refresh at 12:00 AM E[SD]T$/);

  await goTo("Boss");
  await openSchedule();
  await act(["Daily refresh time", "press"]);
  expect(hint().textContent).toMatch(/^Dailies refresh at 12:00 AM E[SD]T$/);
});

test("clearing the days turns Save off until one is chosen", async () => {
  const { commands } = await openDashboard(`/setup/${DAILY}`);
  await openSchedule();
  await press("Clear days");
  await press("Save");
  expect(commands).toEqual([]);
  expect(described(find("button", "Save"))).toContain("Choose at least one day");

  await act(["Fri", "setPressed", true]);
  await press("Save");
  const { body, answer } = only(commands);
  expect(body).toMatchObject({ trigger: { at: "21:05:00", days: ["Fri"] } });
  await answer(refused());

  await press("Clear days");
  await press("All days");
  await press("Save");
  expect(commands.at(-1)?.body).toMatchObject({ trigger: { at: "21:05:00", days: DAYS } });
});

test("choosing a day again after clearing a schedule saves it instead of removing it", async () => {
  const { commands } = await openDashboard(`/setup/${BOSS}`);
  await openSchedule();
  await press("Clear days");
  find("button", "Remove schedule");
  await act(["Tue", "setPressed", true]);
  await press("Save");
  expect(only(commands).body).toMatchObject({
    type: "set_schedule",
    trigger: { ...evening.trigger, days: ["Tue"] },
  });
});

test("editing only days keeps saved seconds until the start time changes", async () => {
  const withSeconds = { ...evening, trigger: { at: "18:30:45", days: ["Mon"] } };
  const { commands } = await openDashboard(
    `/setup/${BOSS}`,
    twoSetups({
      setups: [setup({ id: BOSS, name: "Boss", members: ["ruby"], planned: withSeconds })],
    }),
  );
  await openSchedule();
  await act(["Tue", "setPressed", true]);
  await press("Save");
  expect(only(commands).body).toMatchObject({
    type: "set_schedule",
    trigger: { at: "18:30:45", days: ["Mon", "Tue"] },
  });
  await only(commands).answer(accepted());

  await openSchedule();
  await act(["Starts at", "setValue", "19:15"]);
  await press("Save");
  expect(commands.at(-1)?.body).toMatchObject({
    type: "set_schedule",
    trigger: { at: "19:15:00", days: ["Mon"] },
  });
});

test("the schedule line says when it starts and that schedules are paused", async () => {
  const planned = { ...evening, next: { kind: "paused" } };
  await openDashboard(
    `/setup/${BOSS}`,
    twoSetups({ setups: [setup({ id: BOSS, name: "Boss", members: ["ruby"], planned })] }),
  );
  expect(find(".schedule-trigger").textContent?.trim()).toBe("Mondays at 6:30 PM·Paused");
});

test("going back to another setup closes the schedule without touching either one", async () => {
  const { commands } = await openDashboard(`/setup/${BOSS}`);
  await goTo("Daily");
  await openSchedule();
  await act(["Mon", "setPressed", false]);

  await goBack("Boss");
  expect(schedule()).toBeNull();
  expect(commands).toEqual([]);

  await openSchedule();
  expect(startsAt()).toBe("06:30 PM");
  await press("Save");
  expect(commands.map(({ body }) => body)).toEqual([
    {
      instance: "instance",
      sentAt: expect.any(Number),
      type: "set_schedule",
      setupId: BOSS,
      accountsRevision: 3,
      trigger: evening.trigger,
    },
  ]);
  await only(commands).answer(accepted());
  expect(schedule()).toBeNull();
});

for (const [outcome, answer] of [
  ["accepted", accepted],
  ["refused", refused],
] as const) {
  test(`a schedule save ${outcome} after going to another setup leaves its open draft alone`, async () => {
    const { commands } = await openDashboard(`/setup/${BOSS}`);
    await goTo("Daily");
    await openSchedule();
    await press("Save");
    const { body, answer: resolve } = only(commands);
    expect(body).toMatchObject({ type: "set_schedule", setupId: DAILY });

    await goBack("Boss");
    await openSchedule();
    await act(["Starts at", "setValue", "07:15"]);
    await resolve(answer());
    expect(schedule()).not.toBeNull();
    expect(schedule()?.querySelector('[role="alert"]')).toBeNull();
    expect(startsAt()).toBe("07:15 AM");
    expect(commands).toHaveLength(1);
  });
}

test("removing a schedule clears only the setup it was opened on", async () => {
  const { commands } = await openDashboard(`/setup/${BOSS}`);
  await openSchedule();
  await press("Clear days");
  await press("Remove schedule");
  await goTo("Daily");
  await openSchedule();
  const { body, answer } = only(commands);
  expect(body).toEqual({
    instance: "instance",
    sentAt: expect.any(Number),
    type: "clear_schedule",
    setupId: BOSS,
    accountsRevision: 3,
  });
  await answer(accepted());
  expect(schedule()).not.toBeNull();
});

test("a schedule saves against the accounts it was opened with", async () => {
  const { commands, update } = await openDashboard(`/setup/${BOSS}`);
  await openSchedule();
  await update(twoSetups({ accountsRevision: 4 }));
  await press("Save");
  const { body, answer } = only(commands);
  expect(body).toMatchObject({ setupId: BOSS, accountsRevision: 3 });
  await answer(refused());
  expect(schedule()?.querySelector('[role="alert"]')?.textContent).toBe("Accounts changed.");
});

test("a restarted Mira closes the open schedule", async () => {
  const { update } = await openDashboard(`/setup/${BOSS}`);
  await openSchedule();
  await update(twoSetups({ instance: "restarted" }));
  expect(schedule()).toBeNull();
});

const setupName = () => find<HTMLInputElement>("input", "Setup name").value;

test("a stale setup save can retry after another setup changes without losing the draft", async () => {
  const { commands, update } = await openDashboard(`/setup/${DAILY}`);
  await press("Edit");
  await name("Dailies");
  await press("Save");
  await only(commands).answer(Response.json({ error: "Reload the page." }, { status: 412 }));
  expect(find(".setup-dialog").textContent).not.toContain("Reload the page");
  await update(twoSetups({ accountsRevision: 4, setups: [setup({ members: ["ruby"] })] }));
  await press("Save");
  expect(commands.map(({ body }) => body)).toMatchObject([
    { accountsRevision: 3, setup: { name: "Dailies" } },
    { accountsRevision: 4, setup: { name: "Dailies" } },
  ]);
  await only(commands.slice(1)).answer(accepted());
  expect(document.querySelector(".setup-dialog")).toBeNull();
});

test("retrying a setup save whose reply was lost doesn't warn about matching changes", async () => {
  const current = daily();
  const { orders, replies, update } = show(current, editor(only(current.setups).id));
  await settle();
  await pickFrom("Step 1 script", "Farm gold");
  replies.push({ kind: "unreachable" });
  await press("Save");
  update(daily({ steps: [step("farm", "Farm gold")] }, { accountsRevision: 4 }));
  await settle();
  await name("Dailies");
  await press("Save");
  expect(orders).toMatchObject([
    { accountsRevision: 3 },
    { accountsRevision: 4, setup: { name: "Dailies", steps: [{ scriptId: "farm" }] } },
  ]);
});

test("a new setup keeps its draft when a picked account disappears", async () => {
  const { orders, update } = show(daily(), editor(null));
  await settle();
  await name("Farm");
  await act(["Accounts", "setValue", ["account:ruby", "account:onyx"]]);
  update(fleet({ accountsRevision: 4, accounts: [account("ruby"), account("opal")] }));
  await settle();
  await press("Create setup");
  expect(orders).toEqual([]);
  expect(find(".setup-dialog [role=alert]").textContent).toContain("accounts were removed");
  await act(["Accounts", "setValue", ["account:ruby", "account:opal"]]);
  await press("Create setup");
  expect(only(orders)).toMatchObject({
    type: "create_setup",
    accountsRevision: 4,
    setup: { name: "Farm", members: ["ruby", "opal"] },
  });
});

test("replacing an edited setup requires reviewing the version being replaced", async () => {
  const current = daily();
  const { orders, update } = show(current, editor(only(current.setups).id));
  await settle();
  await name("Dailies");
  update(daily({ steps: [step("farm", "Farm gold")] }, { accountsRevision: 4 }));
  await settle();
  await press("Save");
  expect(orders).toEqual([]);
  expect(asking()?.textContent).toContain("Farm gold");
  await press("Cancel");
  expect(setupName()).toBe("Dailies");
  expect(stepNames()).toEqual(["Hunt Ultra"]);
  await press("Save");
  update(daily({ name: "Dailies", members: ["jade"] }, { accountsRevision: 5 }));
  await settle();
  await press("Replace setup");
  expect(orders).toEqual([]);
  await press("Save");
  expect(asking()?.textContent).toContain("jade");
  expect(asking()?.textContent).not.toContain("Dailies");
  await press("Replace setup");
  expect(only(orders)).toMatchObject({
    type: "update_setup",
    accountsRevision: 5,
    setup: { name: "Dailies", members: ["ruby", "onyx"] },
  });
});

for (const [outcome, answer] of [
  ["accepted", accepted],
  ["refused", refused],
] as const) {
  test(`a dismissed setup save ${outcome} late keeps the next editor and its draft`, async () => {
    const { commands } = await openDashboard(`/setup/${DAILY}`);
    await press("Edit");
    await press("Save");
    const { body, answer: resolve } = only(commands);
    expect(body).toMatchObject({ type: "update_setup", setupId: DAILY });
    await press("Close");

    await goTo("Boss");
    await press("Edit");
    await name("Boss rush");
    await resolve(answer());
    expect(setupName()).toBe("Boss rush");
    expect(document.querySelector('.setup-dialog [role="alert"]')).toBeNull();
    expect(heading()).toBe("Boss");
  });
}

test("saving a setup closes its editor and shows it", async () => {
  const { commands } = await openDashboard(`/setup/${DAILY}`);
  await press("Edit");
  await press("Save");
  await only(commands).answer(accepted());
  expect(document.querySelector(".setup-dialog")).toBeNull();
  expect(heading()).toBe("Daily");
});

test("deleting the setup on the page from its menu shows every account", async () => {
  const { commands, update } = await openDashboard(`/setup/${BOSS}`);
  await chooseFrom("Boss", "Delete…");
  await press("Delete setup");
  await only(commands).answer(accepted());
  await update(twoSetups({ setups: [setup({ members: ["ruby"] })] }));
  await vi.waitFor(() => expect(heading()).toBe("Overview"));
});

test("a dismissed run finishing late keeps the setup editor and its draft", async () => {
  const { commands } = await openDashboard("/");
  await press("Run…");
  await act(["Accounts", "setValue", ["account:ruby"]]);
  await press("Run on 1 account");
  await press("Close");
  await goTo("Boss");
  await press("Edit");
  await name("Boss rush");
  await only(commands).answer(accepted());
  expect(setupName()).toBe("Boss rush");
});

test("clearing a queue warns that completed queue history is cleared too", async () => {
  const start = fleet({
    accounts: [
      account("ruby", {
        queue: {
          paused: false,
          waiting: [{ id: 1, index: 1, scriptId: "hunt", name: "Hunt" }],
        },
        actions: ["clear_queue"],
      }),
    ],
  });
  await openDashboard("/account/ruby", start);
  await press("Clear");
  const body = document.querySelector(".dialog-body")?.textContent ?? "";
  expect(body).toContain("1 waiting script leaves the queue");
  expect(body).toContain("finished queue history is cleared too");
});

test("closing from an account's page says what stops", async () => {
  const finished = { ...row().script, phase: "finished", time: { kind: "ended", at: 0 } };
  const start = fleet({
    accounts: [
      account("ruby", { tabId: 1, actions: ["close", "stop"] }),
      account("opal", { tabId: 2, script: finished, actions: ["close"] }),
      account("bo", { tabId: null, revision: null, actions: ["close", "stop"] }),
    ],
  });
  await openDashboard("/account/ruby", start);
  const ask = async (name: string, action = "Close") => {
    history.pushState(null, "", `/account/${name}`);
    window.dispatchEvent(new PopStateEvent("popstate"));
    await settle();
    await pressIn(".account-actions", action);
    const said = find('[role="alertdialog"] .dialog-body').textContent;
    await pressIn('[role="alertdialog"]', "Cancel");
    return said;
  };
  expect(await ask("ruby")).toBe("The game closes and its script stops.");
  expect(await ask("opal")).toBe("The game closes.");
  expect(await ask("bo", "Cancel launch")).toBe("bo won't open.");
});

test("closing the selected account keeps its visible log until another account or new tab opens", async () => {
  const start = fleet({
    accounts: [account("ruby", { tabId: 1 }), account("bo", { tabId: 2 })],
  });
  const { update, emit } = await openDashboard("/account/ruby", start);
  void emit("log", {
    tabId: 1,
    lines: [{ id: 1, at: 1000, level: "error", text: "Connection lost before exit" }],
  });
  await vi.waitFor(() =>
    expect(document.querySelector(".log-list")?.textContent).toContain(
      "Connection lost before exit",
    ),
  );

  await update(
    fleet({
      accounts: [
        account("ruby", { presence: "closed", status: "offline", tabId: null, revision: null }),
        account("bo", { tabId: 2 }),
      ],
    }),
  );
  expect(document.querySelector(".log-list")?.textContent).toContain("Connection lost before exit");
  expect(document.querySelector(".log-list")?.textContent).toContain("This tab closed.");

  await update(
    fleet({
      accounts: [account("ruby", { tabId: 3 }), account("bo", { tabId: 2 })],
    }),
  );
  expect(document.querySelector(".log-list")?.textContent).not.toContain(
    "Connection lost before exit",
  );
});

const logged = (...start: LogItem[]) => {
  const [items, setItems] = createSignal<readonly LogItem[]>(start);
  const shown = show(fleet({ accounts: [account("ruby")] }), (list) => (
    <AccountView
      memberKey={only(list()).key}
      back={{ kind: "all" }}
      log={{ ...emptyLog(null), items: items() }}
      onBack={() => {}}
      onRun={() => {}}
    />
  ));
  return { ...shown, add: (item: LogItem) => setItems((current) => [...current, item]) };
};
const killed: LogItem = { kind: "line", line: { id: 1, at: 1_000, level: "info", text: "Killed" } };

test("copying the log says so when the browser blocks the clipboard", async () => {
  vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
  const { failed } = logged(killed);
  await settle();
  await press("Copy");
  expect(failed).toEqual([
    "Couldn't copy the log. Allow clipboard access for this page and try again.",
  ]);
});

const exporting = async (createWritable: () => Promise<unknown>) => {
  const picker = vi.fn(async (_options: { suggestedName: string }) => ({ createWritable }));
  vi.stubGlobal("showSaveFilePicker", picker);
  const { failed } = logged(killed);
  await settle();
  await press("Export");
  return { failed, name: picker.mock.calls[0]?.[0].suggestedName };
};

test("exporting the log writes its lines to the file the person chose", async () => {
  const saved: string[] = [];
  let closed = false;
  const { failed, name } = await exporting(async () => ({
    write: async (text: string) => saved.push(text),
    close: async () => {
      closed = true;
    },
  }));
  expect(name).toMatch(/^ruby log \d{4}-\d{2}-\d{2}\.txt$/i);
  expect(saved).toEqual([logText([killed])]);
  expect(closed).toBe(true);
  expect(failed).toEqual([]);
});

test("exporting the log says so when the file can't be written", async () => {
  const { failed } = await exporting(() =>
    Promise.reject(new DOMException("denied", "NotAllowedError")),
  );
  expect(failed).toEqual(["Couldn't save the log. Try again in a different folder."]);
});

test("cancelling an export says nothing", async () => {
  const picker = vi.fn(() => Promise.reject(new DOMException("cancelled", "AbortError")));
  vi.stubGlobal("showSaveFilePicker", picker);
  const { failed } = logged(killed);
  await settle();
  await press("Export");
  expect(picker).toHaveBeenCalledOnce();
  expect(failed).toEqual([]);
});

test("exporting downloads the log in a browser without a save dialog", async () => {
  const downloads: { name: string; blob: Blob | undefined }[] = [];
  let blob: Blob | undefined;
  vi.stubGlobal(
    "URL",
    Object.assign(class extends URL {}, {
      createObjectURL: (made: Blob) => {
        blob = made;
        return "blob:log";
      },
      revokeObjectURL() {},
    }),
  );
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
    this: HTMLAnchorElement,
  ) {
    downloads.push({ name: this.download, blob });
  });
  logged(killed);
  await settle();
  await press("Export");
  expect(downloads.map(({ name }) => name)).toEqual([expect.stringMatching(/^ruby log .+\.txt$/i)]);
  expect(await downloads[0]?.blob?.text()).toBe(logText([killed]));
});

test("searching shows and copies only the matching lines until it's cleared", async () => {
  const writeText = vi.fn<(text: string) => Promise<void>>(() => Promise.resolve());
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  const waiting: LogItem = {
    kind: "line",
    line: { id: 2, at: 2_000, level: "info", text: "Waiting" },
  };
  const { failed } = logged(killed, waiting);
  const rows = () => [...document.querySelectorAll(".log-text")].map((row) => row.textContent);
  await settle();
  await act(["Search output", "setValue", "wait"]);
  expect(rows()).toEqual(["Waiting"]);
  await press("Copy");
  expect(writeText.mock.calls).toEqual([[logText([waiting])]]);
  expect(find("button", "Copied")).toBeDefined();
  expect(failed).toEqual([]);

  await act(["Search output", "setValue", "dragon"]);
  expect(find(".log-list").textContent).toBe("No matching output.");
  for (const name of ["Copied", "Export"]) {
    expect(find("button", name).getAttribute("aria-disabled")).toBe("true");
  }

  await press("Clear search");
  expect(rows()).toEqual(["Killed", "Waiting"]);
});

test("the log follows new lines and size changes, but not while text in it is selected", async () => {
  const resizes: { element: Element; run: () => void }[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      run: () => void;
      constructor(run: () => void) {
        this.run = run;
      }
      observe(element: Element) {
        resizes.push({ element, run: this.run });
      }
      unobserve() {}
      disconnect() {}
    },
  );
  const { add } = logged(killed);
  await settle();
  const list = find(".log-list");
  const rows = () => list.querySelectorAll(".log-text");
  Object.defineProperty(list, "scrollHeight", { get: () => rows().length * 20 });
  const scrolledAfterLine = async (id: number) => {
    add({ kind: "line", line: { id, at: 1_000 * id, level: "info", text: "Waiting" } });
    await settle();
    return list.scrollTop;
  };
  const scrolledAfterResize = () => {
    list.scrollTop = 0;
    for (const { element, run } of resizes) if (element === list) run();
    return list.scrollTop;
  };
  expect(await scrolledAfterLine(2)).toBe(40);

  const selection = getSelection();
  selection?.setBaseAndExtent(find("#log-title"), 0, rows().item(0), 1);
  expect(await scrolledAfterLine(3)).toBe(40);
  expect(scrolledAfterResize()).toBe(0);

  selection?.removeAllRanges();
  expect(scrolledAfterResize()).toBe(60);
  expect(await scrolledAfterLine(4)).toBe(80);
});

test("slash goes to the log's search from anywhere on the page", async () => {
  logged(killed);
  await settle();
  const field = find("input", "Search output");
  for (const from of [find("button", "Copy"), find(".log-list")]) {
    expect(await slash(from)).toBe(field);
  }
  expect(find(".log .search-keys").textContent).toContain("/");
});

test("a refused 422 setup save marks an edited script stale and fleet updates never revert it", async () => {
  const refreshed = {
    ...LIBRARY,
    entries: [entry("hunt", { name: "Hunt Ultra" }), entry("farm-v2", { name: "Farm gold" })],
  };
  const start = twoSetups();
  const { commands, update } = await openDashboard(`/setup/${DAILY}`, start, [LIBRARY, refreshed]);
  await press("Edit");
  await name("Daily renamed");
  await pickFrom("Step 1 script", "Farm gold");
  await press("Save");
  await only(commands).answer(
    Response.json({ error: "The script changed or moved." }, { status: 422 }),
  );
  await vi.waitFor(() => expect(find("button", "Save").getAttribute("aria-disabled")).toBe("true"));
  expect(setupName()).toBe("Daily renamed");

  await update(twoSetups({ revision: start.revision + 1 }));
  expect(find("button", "Save").getAttribute("aria-disabled")).toBe("true");
  await press("Save");
  expect(commands).toHaveLength(1);

  await pickFrom("Step 1 script", "Farm gold");
  expect(find("button", "Save").getAttribute("aria-disabled")).toBeNull();
  await press("Save");
  expect(commands).toHaveLength(2);
  expect(commands[1]?.body).toMatchObject({
    type: "update_setup",
    setupId: DAILY,
    setup: { name: "Daily renamed", steps: [{ scriptId: "farm-v2", presetId: null }] },
  });
});

const unopened = { presence: "closed", status: "offline", statusLabel: "Offline", tabId: null };
const WEEKLY = "3f2504e0-4f89-41d3-9a0c-0305e82c3301";

test("the sidebar holds the same things on every page", async () => {
  await openDashboard(
    "/",
    fleet({ accounts: [account("ruby"), account("bo", failedLogin)], setups: [setup()] }),
  );
  const links = () =>
    [...document.querySelectorAll(".sidebar a")].map((link) => [
      link.textContent.trim(),
      link.getAttribute("aria-current"),
    ]);
  const overview = "Overview1 needs you";
  const daily = "DailyHunt Ultra";
  expect(names()).toEqual(["bo", "ruby"]);
  expect(links()).toEqual([
    [overview, "page"],
    [daily, null],
  ]);

  await follow(find(".accounts a[href='/account/ruby']"), "ruby");
  expect(links()).toEqual([
    [overview, "true"],
    [daily, null],
  ]);

  await goTo("Daily");
  expect(links()).toEqual([
    [overview, null],
    [daily, "page"],
  ]);
});

const failedLogin = {
  status: "needsYou",
  statusLabel: "Needs you",
  login: "failed",
  script: null,
  blocker: { kind: "loginFailed", label: "Login failed" },
  actions: ["close", "login"],
};
const counts = () => [...document.querySelectorAll(".filter")].map((each) => each.textContent);

test("a count under the title shows only its accounts until it's pressed again", async () => {
  await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby"),
        account("jade", unopened),
        account("bo", failedLogin),
        account("opal", failedLogin),
      ],
    }),
  );
  expect(counts()).toEqual(["2 need you", "1 running", "1 offline"]);
  expect(names()).toEqual(["bo", "opal", "ruby", "jade"]);

  await press("1 offline");
  expect(names()).toEqual(["jade"]);
  expect(find("button", "1 offline").ariaPressed).toBe("true");
  await press("1 running");
  expect(names()).toEqual(["ruby"]);
  await press("1 running");
  expect(names()).toEqual(["bo", "opal", "ruby", "jade"]);
});

const fixes = () =>
  [...document.querySelectorAll(".accounts .btn")].map((button) => button.textContent);

test("a game that couldn't start offers to close its tab from both views", async () => {
  const ruby = account("ruby", {
    ...failedLogin,
    login: "broken",
    blocker: { kind: "gameFailed", label: "Couldn't start" },
    actions: ["close"],
  });
  const { commands } = await openDashboard("/", fleet({ accounts: [ruby] }));
  await press("1 needs you");
  const close = only(
    agent.snapshot().filter((item) => item.component === "button" && item.label === "Close tab"),
  );
  await act([close.ref, "press"]);
  expect(asking()?.textContent).toContain("Close ruby?");
  await press("Cancel");
  expect(commands).toHaveLength(0);

  await follow(find(".accounts [href='/account/ruby']"), "ruby");
  expect(find(".account-actions").textContent).toBe("");
  await pressIn(".blocker", "Close tab");
  await pressIn('[role="alertdialog"]', "Close tab");
  expect(only(commands).body).toMatchObject({ type: "close", target: { tabId: 1, revision: 7 } });
});

test("showing the accounts that need you adds their fixes, and lasts until none are left", async () => {
  const fixed = account("bo");
  const { update } = await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby"), account("bo", failedLogin), account("opal", failedLogin)],
    }),
  );
  expect(fixes()).toEqual([]);
  await press("2 need you");
  expect(names()).toEqual(["bo", "opal"]);
  expect(fixes()).toEqual(["Log in", "Log in"]);

  await follow(find(".accounts [href='/account/bo']"), "bo");
  await update(fleet({ accounts: [account("ruby"), fixed, account("opal", failedLogin)] }));
  await goBack("Overview");
  expect(names()).toEqual(["opal"]);

  await update(fleet({ accounts: [account("ruby"), fixed, account("opal")] }));
  expect(names()).toEqual(["ruby", "bo", "opal"]);
  await update(fleet({ accounts: [account("ruby"), fixed, account("opal", failedLogin)] }));
  expect(names()).toEqual(["opal", "ruby", "bo"]);
});

test("following a link to Overview shows every account again", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("bo", failedLogin)] }));
  await press("1 running");
  await follow(find(".accounts [href='/account/ruby']"), "ruby");
  await follow(find(".sidebar a[href='/']"), "Overview");
  expect(names()).toEqual(["bo", "ruby"]);

  await press("1 running");
  expect(names()).toEqual(["ruby"]);
  find(".sidebar a[href='/']").click();
  await settle();
  expect(names()).toEqual(["bo", "ruby"]);
});

test("the page opens its own links, and leaves a click with ⌘ held to the browser", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby")] }));
  const link = () => find(".accounts a");
  const click = (held: MouseEventInit) => {
    const event = new MouseEvent("click", { bubbles: true, cancelable: true, ...held });
    let left = false;
    const stop = (passed: Event) => {
      left = !passed.defaultPrevented;
      passed.preventDefault();
    };
    window.addEventListener("click", stop, { once: true });
    link().dispatchEvent(event);
    return left;
  };
  expect(click({ metaKey: true })).toBe(true);
  await settle();
  expect(heading()).toBe("Overview");

  expect(click({})).toBe(false);
  await settle();
  expect(heading()).toBe("ruby");
  expect(location.pathname).toBe("/account/ruby");
  await goBack("Overview");
});

test("a count's filter doesn't carry over to a setup", async () => {
  await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby"), account("jade", unopened)],
      setups: [setup({ members: ["ruby", "jade"] })],
    }),
  );
  await press("1 offline");
  await goTo("Daily");
  expect(names()).toEqual(["ruby", "jade"]);
});

test("on a phone, accounts that need you always show their fixes", async () => {
  onPhone();
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("bo", failedLogin)] }));
  expect(names()).toEqual(["bo", "ruby"]);
  expect(fixes()).toEqual(["Log in"]);
});

test("the account title shows one status while logging in", () => {
  const ruby = account("ruby", {
    status: "starting",
    statusLabel: "Starting",
    login: "loggingIn",
    attempt: [1, 3],
    script: null,
  });
  show(fleet({ accounts: [ruby] }), page);
  expect(find(".account-title").textContent).toBe("rubyStarting");
});

test("the account page says which script is waiting and sends it the choice", async () => {
  const request = { op: "choose", title: null, message: "Which reward?", choices: ["Axe", "Cape"] };
  const asking = account("ruby", {
    status: "needsYou",
    statusLabel: "Needs you",
    blocker: { kind: "dialog", label: "Script prompt", dialogId: 9, request },
    actions: ["reply_dialog"],
  });
  const { orders } = show(fleet({ accounts: [asking] }), page);
  const section = find(".blocker");
  expect(section.querySelector("h2")?.textContent).toBe("Hunt is waiting for you");
  expect(section.textContent).toContain("Which reward?");
  await press("Cape");
  expect(orders).toEqual([
    { type: "reply_dialog", tabId: 1, dialogId: 9, reply: { kind: "pick", index: 1 } },
  ]);
});

test("paused schedules are explained until they run again, with what missed runs will do", async () => {
  const boss = (next: unknown) => setup({ id: BOSS, name: "Boss", planned: { ...evening, next } });
  const planned = (next: unknown) => fleet({ setups: [setup(), boss(next)] });
  const notice = () => document.querySelector(".banner")?.textContent ?? null;
  const { update } = await openDashboard("/", planned({ kind: "at", at: "2026-12-24T18:30Z" }));
  expect(notice()).toBeNull();

  await update(planned({ kind: "paused" }));
  expect(notice()).toContain("Schedules are paused");
  expect(notice()).not.toContain("missed runs");

  await update(planned({ kind: "overdue" }));
  expect(notice()).toContain("Schedules are paused");
  expect(notice()).toContain("missed runs start right away");

  await update(planned({ kind: "at", at: "2026-12-24T18:30Z" }));
  expect(notice()).toBeNull();
});

test("a lost connection says how long the page has been offline, not when an account last changed", async () => {
  fakeTime();
  const { drop } = await openDashboard("/");
  vi.setSystemTime(Date.now() + 10 * 60_000);
  await pass(10_000);
  expect(status()).toBe("Connected");

  await drop();
  await pass(2_000);
  expect(status()).toBe("Offline");
  vi.setSystemTime(Date.now() + 3 * 60_000);
  await pass(10_000);
  expect(status()).toBe("Offline for 3m");
});

const status = () => document.querySelector(".connection")?.textContent?.trim() ?? null;
const faded = () => document.querySelector(".app[data-stale]") !== null;
const fakeTime = () =>
  vi.useFakeTimers({
    toFake: ["Date", "setInterval", "clearInterval", "setTimeout", "clearTimeout"],
    shouldAdvanceTime: true,
  });
const pass = async (ms: number) => {
  vi.advanceTimersByTime(ms);
  await settle();
};

test("a lost connection fades the page until Mira is back, even with the sidebar hidden", async () => {
  fakeTime();
  const { drop, restore } = await openDashboard("/");
  expect(status()).toBe("Connected");
  expect(faded()).toBe(false);
  await drop();
  await pass(2_000);
  expect(status()).toBe("Offline");
  expect(faded()).toBe(true);

  await press("Hide sidebar");
  expect(status()).toBe("Offline");
  find("main .connection button", "Offline");
  expect(faded()).toBe(true);

  restore();
  await pass(4_000);
  expect(status()).toBe("Connected");
  expect(faded()).toBe(false);
});

test("pressing the offline status reconnects and shows that it is trying until Mira answers and then gives focus to the page", async () => {
  fakeTime();
  const { drop, restore } = await openDashboard("/");
  await drop();
  await pass(2_000);
  const silent = vi.fn(
    (_path: string, init?: RequestInit) =>
      new Promise<Response>((_answer, reject) => {
        init?.signal?.addEventListener("abort", () => reject(new TypeError("aborted")));
      }),
  );
  vi.stubGlobal("fetch", silent);
  const button = find("button", "Offline");
  button.focus();
  button.click();
  await pass(1_000);
  expect(silent).toHaveBeenCalledOnce();
  expect(button.ariaBusy).toBe("true");
  expect(document.activeElement).toBe(button);
  expect(status()).toBe("Offline");

  await pass(15_000);
  expect(button.ariaBusy).not.toBe("true");
  restore();
  button.click();
  await vi.waitFor(() => expect(status()).toBe("Connected"));
  await vi.waitFor(() => expect(document.activeElement).toBe(find("h1")));
});

test("a connection that comes right back never fades the page", async () => {
  fakeTime();
  const { drop, restore } = await openDashboard("/");
  await drop();
  expect(status()).toBe("Offline");
  expect(faded()).toBe(false);

  restore();
  await pass(1_000);
  expect(status()).toBe("Connected");
  await pass(5_000);
  expect(faded()).toBe(false);
});

test("the reconnect tooltip goes away with the offline status when Mira comes back by itself", async () => {
  fakeTime();
  const { drop, restore } = await openDashboard("/");
  await drop();
  await pass(2_000);
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true }));
  find("button", "Offline").focus();
  const tips = () => [...document.querySelectorAll("[role=tooltip][data-open]")];
  await vi.waitFor(() => expect(tips().map((tip) => tip.textContent)).toEqual(["Reconnect"]));
  expect(status()).toBe("Offline");

  restore();
  await pass(4_000);
  expect(status()).toBe("Connected");
  expect(tips()).toEqual([]);
});

test("on a phone, the header says when Mira is offline", async () => {
  onPhone();
  fakeTime();
  const { drop } = await openDashboard("/");
  expect(status()).toBe("Connected");
  await drop();
  await pass(2_000);
  find("header button", "Offline");
});

test("an updated Mira fades the page and asks for a reload right away", async () => {
  const { emit } = await openDashboard("/");
  void emit("hello", { api: API + 1, instance: "instance", streamId: live.streamId, time: 40 });
  await vi.waitFor(() => find("button", "Reload to update"));
  expect(faded()).toBe(true);
  expect(status()).toBe("Reload to update");
});

test("focus moves to the heading when a focused account is removed", async () => {
  const { update } = await openDashboard("/", fleet({ accounts: [account("ruby")] }));
  find(".accounts a").focus();

  await update(fleet({ accounts: [] }));
  expect(names()).toEqual([]);
  expect(document.activeElement).toBe(find("h1"));
});

const searchField = () => find<HTMLInputElement>('[role="combobox"]', "Search");
const searchOpen = () => document.querySelector('[role="dialog"][aria-label="Search"]') !== null;
const results = () =>
  [...document.querySelectorAll('[role="option"] .search-name')].map((name) => name.textContent);
const search = async (query: string) => {
  searchField().value = query;
  searchField().dispatchEvent(new InputEvent("input", { bubbles: true }));
  await settle();
};
const key = async (target: HTMLElement, init: KeyboardEventInit) => {
  target.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  await settle();
};
const openSearch = async () => {
  const row = find("button.nav");
  row.focus();
  row.click();
  await settle();
};

const pills = () => [
  ...document.querySelectorAll<HTMLElement>('[role="group"][aria-label="Show"] button'),
];
const filters = () => pills().map((pill) => pill.textContent.trim());
const filter = async (name: string) => {
  const pill = only(pills().filter((each) => each.textContent.startsWith(name)));
  pill.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
  pill.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
  await settle();
};
const highlighted = () => find('[role="option"][data-highlighted] .search-name').textContent;
const emptyText = () => find('[role="dialog"] [role="status"]').textContent;

test("search lists setups, then accounts, then actions, and Enter opens the highlighted one", async () => {
  await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby"), account("jade"), account("rubicon", unopened)],
      setups: [setup()],
    }),
  );
  await openSearch();
  expect(document.activeElement).toBe(searchField());
  const actions = ["New setup", "Run…", "Launch all"];
  expect(results()).toEqual(["Daily", "ruby", "jade", "rubicon", ...actions]);

  await search("opal");
  expect(results()).toEqual([]);
  expect(emptyText()).toBe("Nothing matches.");

  await search("ultra");
  expect(results()).toEqual(["Daily"]);

  await search("ru");
  expect(results()).toEqual(["ruby", "jade", "rubicon", "Run…"]);

  await search("rub");
  await key(searchField(), { key: "ArrowDown" });
  await key(searchField(), { key: "Enter" });
  await vi.waitFor(() => expect(heading()).toBe("rubicon"));
  expect(searchOpen()).toBe(false);
});

test("search gathers the accounts that needed you when it opened, until you type", async () => {
  const setups = [setup()];
  const { update } = await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby"), account("jade"), account("rubicon", failedLogin)],
      setups,
    }),
  );
  const groups = () =>
    [...document.querySelectorAll('[role="dialog"] [role="group"][aria-labelledby]')].map(
      (group) => [
        document.getElementById(group.getAttribute("aria-labelledby") ?? "")?.textContent.trim(),
        ...[...group.querySelectorAll('[role="option"]')].map((option) => option.textContent),
      ],
    );
  await openSearch();
  await filter("Accounts");
  expect(groups()).toEqual([
    ["Needs you", "rubiconLogin failed"],
    ["Accounts", "rubyHuntRunning", "jadeHuntRunning"],
  ]);
  expect(filters()).toEqual(["All 7", "Setups 1", "Accounts 3", "Actions 3"]);
  expect(highlighted()).toBe("rubicon");

  await update(
    fleet({
      accounts: [account("ruby"), account("jade", failedLogin), account("rubicon")],
      setups,
    }),
  );
  expect(groups()).toEqual([
    ["Needs you", "rubiconHuntRunning"],
    ["Accounts", "rubyHuntRunning", "jadeNeeds you"],
  ]);

  await search("rub");
  expect(groups()).toEqual([["Accounts", "rubyHuntRunning", "rubiconHuntRunning"]]);

  await key(searchField(), { key: "Escape" });
  await key(searchField(), { key: "Escape" });
  await openSearch();
  expect(groups()[0]).toEqual(["Needs you", "jadeLogin failed"]);
});

test("clearing a search or changing its filter highlights the first result again", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("jade")] }));
  await openSearch();
  await search("run…");
  expect(highlighted()).toBe("Run…");
  await key(searchField(), { key: "Escape" });
  expect(highlighted()).toBe("ruby");

  await filter("Actions");
  expect(highlighted()).toBe("New setup");
  await key(searchField(), { key: "ArrowDown" });
  expect(highlighted()).toBe("Run…");
  await filter("All");
  expect(highlighted()).toBe("ruby");
});

test("pointing at a result leaves the highlight where it was", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("jade")] }));
  await openSearch();
  find(".search-name", "jade").dispatchEvent(
    new PointerEvent("pointermove", {
      bubbles: true,
      pointerType: "mouse",
      clientX: 9,
      clientY: 9,
    }),
  );
  await settle();
  expect(highlighted()).toBe("ruby");
});

test("search filters narrow the results to one kind and count what matches", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("jade")] }));
  await openSearch();
  expect(filters()).toEqual(["All 5", "Setups 0", "Accounts 2", "Actions 3"]);

  await search("ruby");
  expect(filters()).toEqual(["All 1", "Setups 0", "Accounts 1", "Actions 0"]);
  await filter("Actions");
  expect(document.activeElement).toBe(searchField());
  expect(results()).toEqual([]);
  expect(emptyText()).toBe("No actions match.");
  await filter("Setups");
  expect(emptyText()).toBe("A setup runs scripts on a group of accounts.");
  await filter("All");
  expect(results()).toEqual(["ruby"]);
});

test("search opens setups and the dialogs its actions name", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby")], setups: [setup()] }));
  const choose = async (query: string) => {
    await openSearch();
    await search(query);
    await key(searchField(), { key: "Enter" });
    expect(searchOpen()).toBe(false);
  };
  const dialogTitle = () => find('[role="dialog"] h2').textContent;
  await choose("daily");
  await vi.waitFor(() => expect(heading()).toBe("Daily"));

  await choose("new setup");
  expect(find('[role="dialog"]').ariaLabel).toBe("New setup");
  await key(find('[role="dialog"]'), { key: "Escape" });
  expect(document.activeElement).toBe(find("h1"));

  await choose("run…");
  expect(dialogTitle()).toBe("Run script");
});

test("Launch all in search launches only the accounts that can launch", async () => {
  const closed = { ...unopened, actions: ["launch"] };
  const { commands } = await openDashboard(
    "/",
    fleet({ accounts: [account("ruby"), account("jade", closed), account("opal", closed)] }),
  );
  await openSearch();
  await search("launch all");
  await key(searchField(), { key: "Enter" });
  expect(commands.map(({ body }) => body)).toMatchObject([
    { type: "launch", accountId: "jade" },
    { type: "launch", accountId: "opal" },
  ]);
});

test("Escape clears a search, then closes it and returns focus to where it opened", async () => {
  await openDashboard("/");
  await openSearch();
  await search("rub");
  await key(searchField(), { key: "Escape" });
  expect(searchField().value).toBe("");
  await key(searchField(), { key: "Escape" });
  expect(searchOpen()).toBe(false);
  expect(document.activeElement).toBe(find("button.nav"));
});

test("with the sidebar hidden, every page has a Search button that opens search and gets focus back", async () => {
  await openDashboard("/");
  const bars = () => document.querySelectorAll("main .search-bar").length;
  const open = async () => {
    const bar = find("main .search-bar");
    expect(bar.textContent).toContain("Search");
    bar.focus();
    bar.click();
    await settle();
    expect(searchOpen()).toBe(true);
    return bar;
  };
  expect(bars()).toBe(0);
  await press("Hide sidebar");
  for (const name of ["Daily", "ruby"]) {
    const bar = await open();
    await key(searchField(), { key: "Escape" });
    await vi.waitFor(() => expect(searchOpen()).toBe(false));
    expect(document.activeElement).toBe(bar);

    await open();
    await search(name);
    await key(searchField(), { key: "Enter" });
    await vi.waitFor(() => expect(heading()).toBe(name));
  }
  expect(bars()).toBe(1);
  await press("Show sidebar");
  expect(bars()).toBe(0);
});

test("the search shortcut works with the sidebar hidden, but not over another dialog", async () => {
  await openDashboard("/");
  await press("Hide sidebar");
  await press("Run…");
  await key(document.body, { key: "k", code: "KeyK", ctrlKey: true });
  expect(searchOpen()).toBe(false);
  await press("Close");
  await key(document.body, { key: "k", code: "KeyK", ctrlKey: true });
  expect(searchOpen()).toBe(true);
  await key(searchField(), { key: "k", code: "KeyK", ctrlKey: true });
  expect(searchOpen()).toBe(false);
});

const sidebarEdge = () => find('[role="separator"]', "Resize sidebar");
const sidebarWidth = () => {
  const width = Number(sidebarEdge().ariaValueNow);
  expect(document.querySelector(".sidebar") !== null).toBe(width > 0);
  return width;
};

async function onEdge(key: string, held: KeyboardEventInit = {}) {
  sidebarEdge().dispatchEvent(
    new KeyboardEvent("keydown", { key, ...held, bubbles: true, cancelable: true }),
  );
  await settle();
  return sidebarWidth();
}

async function dragEdge(from: number, to: readonly number[], end: "drop" | "escape" = "drop") {
  const fire = (type: string, clientX: number) =>
    sidebarEdge().dispatchEvent(
      new PointerEvent(type, { clientX, pointerId: 1, isPrimary: true, bubbles: true }),
    );
  const seen: number[] = [];
  fire("pointerdown", from);
  for (const x of to) {
    fire("pointermove", x);
    await new Promise(requestAnimationFrame);
    await settle();
    seen.push(sidebarWidth());
  }
  if (end === "escape") {
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  }
  fire("pointerup", to.at(-1) ?? from);
  await settle();
  return seen;
}

test("dragging the sidebar's edge resizes it, and past half its narrowest hides it", async () => {
  await openDashboard("/");
  expect(await dragEdge(210, [302, 900, 122, 70, 252])).toEqual([300, 400, 160, 0, 250]);
  expect(sidebarWidth()).toBe(250);

  expect(await dragEdge(250, [320, 10], "escape")).toEqual([320, 0]);
  expect(sidebarWidth()).toBe(250);
});

test("the sidebar comes back at the width it was hidden from, even on the next visit", async () => {
  await openDashboard("/");
  await dragEdge(208, [300]);
  await press("Hide sidebar");
  expect(sidebarWidth()).toBe(0);
  await press("Show sidebar");
  expect(sidebarWidth()).toBe(300);

  await dragEdge(300, [200, 10]);
  unmount?.();
  document.body.replaceChildren();
  await openDashboard("/");
  expect(sidebarWidth()).toBe(0);
  await press("Show sidebar");
  expect(sidebarWidth()).toBe(300);
});

test("the sidebar's edge works from the keyboard", async () => {
  await openDashboard("/");
  expect(await onEdge("ArrowRight")).toBe(216);
  expect(await onEdge("ArrowLeft", { shiftKey: true })).toBe(176);
  expect(await onEdge("Home")).toBe(160);
  expect(await onEdge("ArrowLeft")).toBe(160);
  expect(await onEdge("End")).toBe(400);
  expect(await onEdge("Enter")).toBe(0);
  expect(await onEdge("ArrowRight")).toBe(0);
  expect(await onEdge("Enter")).toBe(400);
  expect(await onEdge("ArrowLeft", { altKey: true })).toBe(400);
  expect(await onEdge("ArrowLeft", { metaKey: true })).toBe(400);
});

test("a narrow window limits the sidebar without changing its saved width", async () => {
  await openDashboard("/");
  await dragEdge(208, [380]);
  vi.stubGlobal("innerWidth", 640);
  await dragEdge(320, [500]);
  expect(sidebarWidth()).toBe(380);
  expect(await onEdge("ArrowRight")).toBe(380);
  expect(await onEdge("ArrowLeft")).toBe(312);
  expect(await onEdge("End")).toBe(320);
});

const toolsIn = (place: string) => ({
  status: document.querySelector(`${place} .connection`)?.textContent?.trim() ?? null,
  buttons: [...document.querySelectorAll(`${place} :is(.redact-trigger, .theme-trigger)`)].map(
    (each) => each.ariaLabel,
  ),
});
const noTools = { status: null, buttons: [] };
const allTools = { status: "Connected", buttons: ["Redact", "Theme: System"] };

test("the connection status, Redact and theme are in the top bar on a phone", async () => {
  onPhone();
  await openDashboard("/");
  expect(toolsIn(".topbar")).toEqual(allTools);
  expect(toolsIn("main")).toEqual(noTools);
});

test.each(["/", `/setup/${BOSS}`, "/setups", "/account/ruby"])(
  "%s has the connection status, Redact and theme on the page while the sidebar is hidden",
  async (path) => {
    await openDashboard(path);
    expect(toolsIn(".sidebar")).toEqual(allTools);
    expect(toolsIn("main")).toEqual(noTools);
    await press("Hide sidebar");
    expect(toolsIn("main")).toEqual(allTools);
    await press("Show sidebar");
    expect(toolsIn(".sidebar")).toEqual(allTools);
    expect(toolsIn("main")).toEqual(noTools);
  },
);

test("Redact works from the page and keeps focus while the sidebar is hidden", async () => {
  await openDashboard("/setup/" + BOSS);
  await press("Hide sidebar");
  const redact = find("main button", "Redact");
  redact.focus();
  redact.click();
  await settle();
  expect(heading()).not.toBe("Boss");
  expect(document.activeElement).toBe(find("main button", "Redact"));
  expect(find("main button", "Redact").ariaPressed).toBe("true");
});

test("the sidebar lists every setup, marks the open one and starts a new one", async () => {
  await openDashboard(
    "/",
    fleet({
      setups: [
        setup({ summary: "Hunt Ultra" }),
        setup({ id: WEEKLY, name: "Weekly", steps: [], summary: null }),
      ],
    }),
  );
  const rows = [...document.querySelectorAll(".sidebar .setup-lines")];
  expect(rows.map((row) => [...row.children].map((line) => line.textContent))).toEqual([
    ["Daily", "Hunt Ultra"],
    ["Weekly", "No script"],
  ]);
  const marked = () => find(".sidebar [aria-current=page]").textContent.trim();
  expect(marked()).toBe("Overview");
  await goTo("Weekly");
  expect(marked()).toBe("WeeklyNo script");

  await press("New setup");
  expect(find('[role="dialog"]').ariaLabel).toBe("New setup");
});

const chooseFrom = async (name: string, item: string) => {
  await press(`${name} actions`);
  find('[role="menuitem"]', item).click();
  await settle();
};

for (const [where, path] of [
  ["sidebar", "/"],
  ["phone's list", "/setups"],
] as const) {
  test(`a setup's menu in the ${where} edits it and gives focus back`, async () => {
    if (path === "/setups") onPhone();
    const { commands } = await openDashboard(path);
    await chooseFrom("Boss", "Edit");
    expect(setupName()).toBe("Boss");
    await press("Close");
    await vi.waitFor(() => expect(document.activeElement).toBe(find("button", "Boss actions")));
    expect(commands).toEqual([]);
  });

  test(`a setup's menu in the ${where} asks before deleting it`, async () => {
    if (path === "/setups") onPhone();
    const { commands, update } = await openDashboard(path);
    const page = heading();
    await chooseFrom("Boss", "Delete…");
    expect(find('[role="alertdialog"] h2').textContent).toBe("Delete Boss?");
    await press("Cancel");
    expect(commands).toEqual([]);

    await chooseFrom("Boss", "Delete…");
    await press("Delete setup");
    const { body, answer } = only(commands);
    expect(body).toEqual({
      instance: "instance",
      sentAt: expect.any(Number),
      type: "delete_setup",
      setupId: BOSS,
      accountsRevision: 3,
    });
    await answer(accepted());
    await vi.waitFor(() => expect(document.activeElement).toBe(find("button", "Boss actions")));
    await update(twoSetups({ setups: [setup({ members: ["ruby"] })] }));
    expect(document.querySelector('[aria-label="Boss actions"]')).toBeNull();
    expect(heading()).toBe(page);
    await vi.waitFor(() => expect(document.activeElement).toBe(find("h1")));
  });
}

const COPY = "9c858901-8a57-4791-81fe-4c455b099bc9";
const copied = () => Response.json({ setupId: COPY });
const withCopy = () =>
  twoSetups({
    setups: [setup({ id: BOSS, name: "Boss" }), setup(), setup({ id: COPY, name: "Boss copy" })],
  });

test("duplicating a setup from its menu shows the copy once it's listed", async () => {
  const { commands, update } = await openDashboard(`/setup/${DAILY}`);
  await chooseFrom("Boss", "Duplicate");
  const { body, answer } = only(commands);
  expect(body).toEqual({
    instance: "instance",
    sentAt: expect.any(Number),
    type: "duplicate_setup",
    setupId: BOSS,
    accountsRevision: 3,
  });
  await answer(copied());
  expect(document.querySelector('[role="menu"]')).toBeNull();
  expect(heading()).toBe("Daily");
  await update(withCopy());
  await vi.waitFor(() => expect(heading()).toBe("Boss copy"));
  await goBack("Daily");
});

test("going somewhere else before a copy arrives stays there", async () => {
  const { commands, update } = await openDashboard("/");
  await chooseFrom("Boss", "Duplicate");
  await only(commands).answer(copied());
  await goTo("Daily");
  await update(withCopy());
  expect(heading()).toBe("Daily");
});

test("choosing the page already open before a copy arrives stays there", async () => {
  const { commands, update } = await openDashboard("/");
  await chooseFrom("Boss", "Duplicate");
  await only(commands).answer(copied());
  find(".sidebar a", "Overview").click();
  await settle();
  await update(withCopy());
  expect(heading()).toBe("Overview");
});

test("a setup duplicated after its menu was closed leaves the page alone", async () => {
  const { commands, update } = await openDashboard("/");
  await chooseFrom("Boss", "Duplicate");
  await press("Boss actions");
  await goTo("Daily");
  await press("Boss actions");
  expect(document.querySelector('[role="menu"]')).not.toBeNull();
  await update(withCopy());
  await only(commands).answer(copied());
  expect(heading()).toBe("Daily");
});

test("a setup duplicated after leaving the phone's list leaves the page alone", async () => {
  onPhone();
  const { commands, update } = await openDashboard("/");
  find("a", "Setups").click();
  await vi.waitFor(() => expect(heading()).toBe("Setups"));
  await chooseFrom("Boss", "Duplicate");
  await goBack("Accounts");
  await update(withCopy());
  await only(commands).answer(copied());
  expect(heading()).toBe("Accounts");
});

test("a setup that can't be duplicated says why and stays put", async () => {
  const { commands } = await openDashboard("/");
  await chooseFrom("Boss", "Duplicate");
  await only(commands).answer(refused());
  expect(find(".toast-title").textContent).toBe("Accounts changed.");
  expect(heading()).toBe("Overview");
});

test("a setup's menu can't open while Mira is unreachable", async () => {
  const { drop } = await openDashboard("/");
  await drop();
  await press("Boss actions");
  expect(find("button", "Boss actions").ariaDisabled).toBe("true");
  expect(document.querySelector('[role="menu"]')).toBeNull();
});

test("with the sidebar hidden, a setup still leads back to Overview", async () => {
  await openDashboard(`/setup/${DAILY}`);
  await press("Hide sidebar");
  find(".crumb", "Overview").focus();
  await follow(find(".crumb", "Overview"), "Overview");
  expect(document.activeElement).toBe(find("h1"));
});

async function follow(link: HTMLElement | undefined, to: string) {
  link?.click();
  await vi.waitFor(() => expect(heading()).toBe(to));
  await settle();
}

const section = (name: string) =>
  only(
    [...document.querySelectorAll<HTMLElement>(".sections a")].filter((link) =>
      link.textContent?.includes(name),
    ),
  );
const current = () => [section("Accounts").ariaCurrent, section("Setups").ariaCurrent];

test("on a phone, every page can switch between accounts and setups", async () => {
  onPhone();
  await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby", { status: "needsYou", statusLabel: "Needs you" })],
      setups: [
        setup({ summary: "Hunt Ultra" }),
        setup({
          id: WEEKLY,
          name: "Weekly",
          members: ["ruby"],
          summary: null,
        }),
      ],
    }),
  );
  expect(current()).toEqual(["page", null]);

  await follow(find(".accounts a"), "ruby");
  expect(current()).toEqual(["true", null]);
  await follow(section("Setups"), "Setups");
  expect(current()).toEqual([null, "page"]);
  const rows = [...document.querySelectorAll<HTMLElement>(".setup-list a")];
  expect(rows.map((row) => row.textContent?.trim())).toEqual([
    "DailyHunt Ultra",
    "WeeklyNo script",
  ]);

  await follow(rows[1], "Weekly");
  await follow(find(".accounts a"), "ruby");
  expect(current()).toEqual([null, "true"]);
  await follow(find(".crumb", "Weekly"), "Weekly");
  await follow(section("Accounts"), "Accounts");
  expect(current()).toEqual(["page", null]);
});

test("on a phone, the header counts the accounts that need you and aren't on the page", async () => {
  onPhone();
  const stuck = { status: "needsYou", statusLabel: "Needs you" };
  const { drop } = await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby", stuck), account("jade", stuck), account("opal")],
      setups: [setup({ members: ["ruby"] })],
    }),
  );
  const elsewhere = () => document.querySelector<HTMLElement>(".elsewhere")?.textContent ?? null;
  expect(elsewhere()).toBeNull();

  await follow(section("Setups"), "Setups");
  expect(elsewhere()).toBe("2 need you");
  await follow(find(".setup-list a"), "Daily");
  expect(elsewhere()).toBe("1 needs you");
  await follow(find(".accounts a"), "ruby");
  expect(elsewhere()).toBe("1 needs you");
  find(".elsewhere").focus();
  await follow(find(".elsewhere"), "Accounts");
  expect(elsewhere()).toBeNull();
  expect(document.activeElement?.id).toBe("pane-title");

  await follow(section("Setups"), "Setups");
  await drop();
  await vi.waitFor(() => expect(elsewhere()).toBeNull());
});

test("on a phone, each account shows its status, script and activity", async () => {
  onPhone();
  const hunt = {
    id: "hunt",
    name: "Hunt Ultra",
    path: "scripts/hunt.ts",
    phase: "running",
    time: { kind: "running", at: Date.now() - 47 * 60_000 },
    activity: "Joining battleon",
  };
  await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby", { status: "running", statusLabel: "Running", script: hunt }),
        account("jade", { ...unopened, login: "offline", script: null }),
      ],
    }),
  );
  const parts = (link: Element) =>
    [...link.querySelectorAll(".nav-name, .tab-label, .tab-script, .tab-detail")].map(
      (part) => part.textContent,
    );
  expect([...document.querySelectorAll(".accounts a")].map(parts)).toEqual([
    ["ruby", "Running 47m", "Hunt Ultra", "Joining battleon"],
    ["jade", "Offline"],
  ]);
});

test("on a phone, picking from search on any page moves focus to the page it opens", async () => {
  onPhone();
  await openDashboard(
    "/",
    fleet({ accounts: [account("ruby"), account("jade")], setups: [setup()] }),
  );
  const pick = async (query: string, to: string) => {
    await press("Search");
    await search(query);
    await key(searchField(), { key: "Enter" });
    await vi.waitFor(() => expect(heading()).toBe(to));
    await settle();
    expect(document.activeElement).toBe(find("h1"));
  };
  await pick("ruby", "ruby");
  await pick("jade", "jade");
  await pick("daily", "Daily");
  await follow(section("Setups"), "Setups");
  await pick("ruby", "ruby");
});

test("on a phone, closing search returns focus to its button", async () => {
  onPhone();
  await openDashboard("/account/ruby", fleet({ accounts: [account("ruby")] }));
  await press("Search");
  await key(searchField(), { key: "Escape" });
  expect(searchOpen()).toBe(false);
  expect(document.activeElement).toBe(find("button", "Search"));
});

test("on a phone, a setup only explains paused schedules when its own is paused", async () => {
  onPhone();
  const paused = { ...evening, next: { kind: "paused" } };
  await openDashboard(
    "/setups",
    fleet({ setups: [setup(), setup({ id: WEEKLY, name: "Weekly", planned: paused })] }),
  );
  const notice = () => document.querySelector(".banner")?.textContent ?? "";
  expect(notice()).toContain("Schedules are paused");
  await follow(find(`.setup-list a[href='/setup/${DAILY}']`), "Daily");
  expect(notice()).toBe("");
  await follow(section("Setups"), "Setups");
  await follow(find(`.setup-list a[href='/setup/${WEEKLY}']`), "Weekly");
  expect(notice()).toContain("Schedules are paused");
});

test("on a phone, a setup opened from a link goes back to Setups", async () => {
  onPhone();
  await openDashboard(`/setup/${DAILY}`);
  await follow(section("Setups"), "Setups");
  await goBack("Daily");
  await follow(find(".crumb", "Setups"), "Setups");
});

test("an account goes back to where it was opened, even after leaving it for Accounts", async () => {
  onPhone();
  await openDashboard(
    `/setup/${DAILY}`,
    fleet({ accounts: [account("ruby")], setups: [setup({ members: ["ruby"] })] }),
  );
  await follow(find(".accounts a"), "ruby");
  await follow(section("Accounts"), "Accounts");
  await goBack("ruby");
  await follow(find(".crumb", "Daily"), "Daily");
});

test("going back returns to where you were in the list", async () => {
  onPhone();
  await openDashboard(
    "/setups",
    fleet({ accounts: [account("ruby")], setups: [setup({ members: ["ruby"] })] }),
  );
  const pane = find(".pane");
  pane.scrollTop = 300;
  await follow(find(".setup-list a"), "Daily");
  expect(pane.scrollTop).toBe(0);

  pane.scrollTop = 200;
  await follow(find(".accounts a"), "ruby");
  expect(pane.scrollTop).toBe(0);

  await follow(find(".crumb"), "Daily");
  expect(pane.scrollTop).toBe(200);
  await follow(find(".crumb"), "Setups");
  expect(pane.scrollTop).toBe(300);

  await follow(section("Accounts"), "Accounts");
  pane.scrollTop = 400;
  await follow(section("Setups"), "Setups");
  await goBack("Accounts");
  expect(pane.scrollTop).toBe(400);
  await follow(section("Setups"), "Setups");

  pane.scrollTop = 250;
  section("Setups").click();
  expect(pane.scrollTop).toBe(0);
  await settle();
});

test("choosing a status shows its accounts from the top", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("onyx")] }));
  const pane = find(".pane");
  pane.scrollTop = 300;
  find(".filter").click();
  await settle();
  expect(pane.scrollTop).toBe(0);
});

const exposed = () =>
  fleet({
    accounts: [
      {
        ...account("canary", {
          tabId: 2,
          place: { server: "Artix", area: "battleon-4242", cell: "Enter" },
        }),
        name: "Canary Main",
      },
    ],
    tabs: [row({ tabId: 9, title: "Canary Tab" })],
    setups: [setup({ id: BOSS, name: "Canary Setup", members: ["canary"] })],
  });

const leaks = () => /canary|4242/i.test(document.body.innerHTML);

async function revisit(path: string) {
  unmount?.();
  document.body.replaceChildren();
  return openDashboard(path, exposed());
}

test("Redact swaps names for aliases and hides room numbers, now and on the next visit", async () => {
  await openDashboard("/", exposed());
  expect(leaks()).toBe(true);
  await press("Redact");
  expect(find("button", "Redact").ariaPressed).toBe("true");
  expect(localStorage.getItem("mira.redact")).toBe("on");
  expect(leaks()).toBe(false);
  for (const text of ["Account 1", "Account 2", "Setup 1"])
    expect(document.body.textContent).toContain(text);

  const link = [...document.querySelectorAll<HTMLElement>(".accounts a")].find((each) =>
    each.textContent?.includes("Account 1"),
  );
  await follow(link, "Account 1");
  expect(location.pathname).toBe("/account/1");
  expect(document.body.textContent).toContain("battleon");
  expect(leaks()).toBe(false);

  await revisit("/account/1");
  expect(heading()).toBe("Account 1");
  expect(location.pathname).toBe("/account/1");
  expect(leaks()).toBe(false);

  await press("Redact");
  expect(localStorage.getItem("mira.redact")).toBeNull();
  expect(location.pathname).toBe("/account/canary");
  expect(heading()).toBe("Canary Main");
});

test("with Redact on, an account's server still shows and can be changed", async () => {
  localStorage.setItem("mira.redact", "on");
  const { commands } = await openDashboard(
    "/account/canary",
    fleet({
      accounts: [
        account("canary", {
          tabId: 2,
          status: "needsYou",
          blocker: { kind: "chooseServer", label: "Choose server" },
          actions: ["select_server"],
        }),
      ],
    }),
  );
  expect(heading()).toBe("Account 1");
  expect(find(".facts").textContent).toContain("ServerArtix");
  const rows = [...document.querySelectorAll<HTMLElement>(".server")];
  expect(rows.map((row) => row.textContent)).toEqual(["ArtixCurrent542 ms", "Yokai542 ms"]);

  only(rows.slice(1)).click();
  await settle();
  expect(only(commands).body).toMatchObject({ type: "select_server", server: "Yokai" });
});

const serversNamed = (...names: string[]): Servers => ({
  status: "done",
  canCheck: false,
  servers: names.map((name) => ({
    name,
    players: 5,
    capacity: 10,
    online: name !== "Twilly",
    members: false,
    pingMs: 42,
  })),
});
const SERVERS = serversNamed("Artix", "Yokai");
const onServer = (server: string | null, actions: readonly string[]) =>
  fleet({
    accounts: [
      account("ruby", { place: server && { server, area: "battleon", cell: "Enter" }, actions }),
    ],
  });
const serverRows = () => [...document.querySelectorAll<HTMLElement>(".server-menu .server")];

test("the picker follows desktop server checks without loading over the list or polling", async () => {
  fakeTime();
  const { emit, commands } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["close", "select_server"]),
  );
  await emit("servers", { ...SERVERS, status: "running", canCheck: false });
  await settle();
  const requests = vi.spyOn(globalThis, "fetch");
  await press("Server: Artix");
  expect(serverRows().map((row) => row.textContent)).toEqual(["ArtixCurrent542 ms", "Yokai542 ms"]);
  expect(document.body.textContent).not.toContain("Checking servers");
  const focused = document.activeElement;
  await pass(10_000);
  await emit("beat", 50);
  await pass(5_000);
  await emit("servers", serversNamed("Artix", "Yokai", "Galanoth"));
  await settle();
  expect(serverRows()).toHaveLength(3);
  expect(document.activeElement).toBe(focused);
  expect(requests).not.toHaveBeenCalled();
  await act(["Servers", "setValue", "Galanoth"]);
  expect(only(commands).body).toMatchObject({ type: "select_server", server: "Galanoth" });
});

test("a cold server picker waits for desktop and respects its retry cooldown", async () => {
  const { emit, commands } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["select_server"]),
    undefined,
    { status: "idle", canCheck: true, servers: [] },
  );
  expect(commands).toEqual([]);
  await press("Server: Artix");
  const first = only(commands);
  expect(first.body).toMatchObject({ type: "check_servers" });
  await first.answer(accepted());
  await emit("servers", { status: "running", canCheck: false, servers: [] });
  await settle();
  expect(find(".servers-panel").textContent).toContain("Checking servers");
  expect(find(".servers-panel").textContent).not.toContain("No servers found");
  await emit("servers", { status: "failed", canCheck: false, servers: [] });
  await settle();
  expect(find<HTMLButtonElement>("button", "Check again").ariaDisabled).toBe("true");
  await emit("servers", { status: "failed", canCheck: true, servers: [] });
  await settle();
  expect(commands).toHaveLength(1);
  await press("Check again");
  expect(commands[1]?.body).toMatchObject({ type: "check_servers" });
  await emit("servers", SERVERS);
  await settle();
  expect(serverRows()).toHaveLength(2);
  expect(find(".servers-panel").textContent).not.toContain("Checking servers");
});

test("an open picker keeps its rows across reconnects and checks the new desktop after a restart", async () => {
  fakeTime();
  const { commands, emit, drop, restore } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["select_server"]),
  );
  await press("Server: Artix");
  await emit("servers", { ...SERVERS, canCheck: true });
  await settle();
  await drop();
  restore();
  await pass(1_000);
  expect(serverRows()).toHaveLength(2);
  await emit("servers", SERVERS);
  await settle();
  expect(commands).toEqual([]);
  await drop();
  restore("restarted");
  await pass(1_000);
  expect(serverRows()).toHaveLength(0);
  await emit("servers", { status: "idle", canCheck: true, servers: [] });
  await settle();
  expect(only(commands).body).toEqual({
    type: "check_servers",
    instance: "restarted",
    sentAt: expect.any(Number),
  });
  await emit("servers", serversNamed("Safiria"));
  await settle();
  expect(only(serverRows()).textContent).toContain("Safiria");
});

test("opening an expired server list requests one check and keeps the rows on failure", async () => {
  const { emit, commands } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["select_server"]),
  );
  await emit("servers", { ...SERVERS, canCheck: true });
  await settle();
  expect(commands).toEqual([]);
  await press("Server: Artix");
  expect(only(commands).body).toMatchObject({ type: "check_servers" });
  expect(serverRows()).toHaveLength(2);
  expect(find(".servers-panel").textContent).not.toContain("Checking servers");
  await only(commands).answer(refused());
  expect(find(".servers-panel").textContent).toContain("These counts may be old");
  expect(serverRows()).toHaveLength(2);
  await emit("servers", SERVERS);
  await settle();
  expect(find(".servers-panel").textContent).not.toContain("Check again");
});

test("an online account changes server from its Server row", async () => {
  const { commands, update } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["close", "select_server"]),
  );
  expect(find(".account-actions").textContent).not.toContain("Server");
  await press("Server: Artix");
  expect(serverRows().map((row) => row.textContent)).toEqual(["ArtixCurrent542 ms", "Yokai542 ms"]);
  expect(serverRows()[0]?.ariaCurrent).toBe("true");

  only(serverRows().slice(1)).click();
  await settle();
  const { body, answer } = only(commands);
  expect(body).toMatchObject({ type: "select_server", server: "Yokai" });
  await answer(accepted());
  expect(serverRows()).toEqual([]);
  expect(document.activeElement).toBe(find("button", "Server: Artix"));

  await update(onServer("Yokai", ["close", "select_server"]));
  find("button", "Server: Yokai");
});

test("arrow keys move through the servers an account can switch to and Enter picks one", async () => {
  const { commands } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["close", "select_server"]),
    undefined,
    serversNamed("Artix", "Galanoth", "Twilly", "Yokai"),
  );
  await press("Server: Artix");
  const focused = () =>
    document.activeElement?.querySelector(".server-name")?.textContent ??
    document.activeElement?.className;
  const move = async (name: string) => {
    const from = document.activeElement;
    if (!(from instanceof HTMLElement)) throw new Error("nothing has focus");
    await key(from, { key: name });
    return focused();
  };
  expect(focused()).toBe("Galanoth");
  expect(await move("ArrowDown")).toBe("Yokai");
  expect(await move("ArrowUp")).toBe("Galanoth");
  expect(await move("End")).toBe("Yokai");
  expect(commands).toEqual([]);

  await move("Enter");
  await move("ArrowUp");
  await move("Enter");
  expect(only(commands).body).toMatchObject({ type: "select_server", server: "Yokai" });
});

test("a server change Mira turns down leaves the list open", async () => {
  const { commands } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["close", "select_server"]),
  );
  await press("Server: Artix");
  only(serverRows().slice(1)).click();
  await settle();
  await only(commands).answer(refused());
  expect(serverRows()).toHaveLength(2);
});

test("an account that starts switching while its server list is open moves focus to the page title", async () => {
  const { update } = await openDashboard(
    "/account/ruby",
    onServer("Artix", ["close", "select_server"]),
  );
  await press("Server: Artix");
  only(serverRows().slice(1)).focus();
  await update(onServer(null, ["close"]));
  expect(serverRows()).toEqual([]);
  expect(document.activeElement).toBe(find("h1"));
});

test("an account that can't change server shows its name as plain text", async () => {
  await openDashboard("/account/ruby", onServer("Artix", ["close"]));
  expect(find(".facts").textContent).toContain("ServerArtix");
  expect(document.querySelector(".server-trigger")).toBeNull();
});

test("turning Redact on takes the username out of the address bar", async () => {
  await openDashboard("/account/canary", exposed());
  await press("Redact");
  expect(location.pathname).toBe("/account/1");
  expect(heading()).toBe("Account 1");
});

test("with Redact on, a setup starts and saves under its real name", async () => {
  localStorage.setItem("mira.redact", "on");
  const { commands, update } = await openDashboard(`/setup/${BOSS}`, exposed());
  expect(heading()).toBe("Setup 1");

  await press("Start");
  expect(only(commands).body).toMatchObject({
    type: "start_setup",
    setupId: BOSS,
    name: "Canary Setup",
  });
  await only(commands).answer(
    Response.json(
      { error: "Some accounts already have scripts.", names: ["Canary Main"], confirm: "c" },
      { status: 409 },
    ),
  );
  expect(asking()?.textContent).toContain("Start Setup 1?");
  expect(asking()?.textContent).toContain("1 account is busy.");
  expect(leaks()).toBe(false);
  await press("Cancel");
  commands.length = 0;

  await press("Edit");
  const current = exposed();
  await update({
    ...current,
    accountsRevision: 4,
    setups: [{ ...only(current.setups), name: "Canary renamed" }],
  });
  expect(find(".setup-dialog").textContent).toContain("The real name is hidden");
  expect(document.querySelector("input[aria-label='Setup name']")).toBeNull();
  expect(leaks()).toBe(false);
  await press("Save");
  expect(only(commands).body).toMatchObject({
    type: "update_setup",
    setupId: BOSS,
    accountsRevision: 4,
    setup: { name: "Canary renamed", members: ["canary"] },
  });
  await only(commands).answer(
    Response.json(
      { error: "Canary Main is also in Canary Setup.", overlap: true },
      { status: 409 },
    ),
  );
  expect(find(".setup-dialog [role=alert]").textContent).toContain(
    "scheduled to start at the same time",
  );
  expect(leaks()).toBe(false);
});

test("with Redact on, an exported log is named after the account's alias", async () => {
  const current = fleet({ accounts: [{ ...account("canary"), name: "Canary Main" }] });
  const picker = vi.fn(async (_options: { suggestedName: string }) => ({
    createWritable: async () => ({ write: async () => {}, close: async () => {} }),
  }));
  vi.stubGlobal("showSaveFilePicker", picker);
  show(redacted(current, learn(NO_ALIASES, current)), (list) => (
    <AccountView
      memberKey={only(list()).key}
      back={{ kind: "all" }}
      log={{ ...emptyLog(null), items: [killed] }}
      onBack={() => {}}
      onRun={() => {}}
    />
  ));
  await settle();
  await press("Export");
  expect(picker.mock.calls[0]?.[0].suggestedName).toMatch(/^Account 1 log \d{4}-\d{2}-\d{2}\.txt$/);
});

test("with Redact on, Search and Run dialogs do not put usernames into the DOM", async () => {
  localStorage.setItem("mira.redact", "on");
  await openDashboard("/", exposed());

  await openSearch();
  expect(leaks()).toBe(false);
  await key(searchField(), { key: "Escape" });

  await press("Run…");
  expect(leaks()).toBe(false);
});

test("refreshing an alias URL keeps its account after another account is removed", async () => {
  localStorage.setItem("mira.redact", "on");
  const closed = { ...unopened, actions: ["launch"] };
  const initial = fleet({
    accounts: [account("hero", closed), account("mage", closed), account("ranger", closed)],
  });
  await openDashboard("/", initial);
  const secondLink = [...document.querySelectorAll<HTMLElement>(".accounts a")][1];
  await follow(secondLink, "Account 2");
  expect(location.pathname).toBe("/account/2");

  const trimmed = fleet({
    accounts: [account("mage", closed), account("ranger", closed)],
  });
  unmount?.();
  document.body.replaceChildren();
  const { commands, update } = await openDashboard("/account/2", trimmed);
  expect(heading()).toBe("Account 2");
  await press("Launch");
  expect(only(commands).body).toMatchObject({ type: "launch", accountId: "mage" });
  await only(commands).answer(Response.json({ ok: true }));

  commands.length = 0;
  await update(
    fleet({
      instance: "restarted-instance",
      accounts: [account("mage", closed), account("ranger", closed)],
    }),
  );
  expect(heading()).toBe("Account 1");
  expect(location.pathname).toBe("/account/1");
  await press("Launch");
  expect(only(commands).body).toMatchObject({ type: "launch", accountId: "mage" });
  await only(commands).answer(Response.json({ ok: true }));

  await update(
    fleet({
      instance: "restarted-same-alias",
      accounts: [account("mage", closed), account("ranger", closed)],
    }),
  );
  expect(location.pathname).toBe("/account/1");
  expect((history.state as { instance?: string } | null)?.instance).toBe("restarted-same-alias");
});

test("opening an alias URL without a saved alias map returns to Overview instead of targeting another account", async () => {
  localStorage.setItem("mira.redact", "on");
  const closed = { ...unopened, actions: ["launch"] };
  const initial = fleet({
    accounts: [account("hero", closed), account("mage", closed), account("ranger", closed)],
  });
  await openDashboard("/", initial);

  const trimmed = fleet({
    accounts: [account("mage", closed), account("ranger", closed)],
  });
  unmount?.();
  document.body.replaceChildren();
  history.replaceState(null, "", "/account/2");
  const { commands: sameBrowser } = await openDashboard("/account/2", trimmed);
  expect(heading()).toBe("Account 2");
  await press("Launch");
  expect(only(sameBrowser).body).toMatchObject({ type: "launch", accountId: "mage" });
  await only(sameBrowser).answer(Response.json({ ok: true }));

  localStorage.removeItem("mira.redact.aliases");
  unmount?.();
  document.body.replaceChildren();
  history.replaceState(null, "", "/account/2");
  await openDashboard("/account/2", trimmed);
  expect(heading()).toBe("Overview");
  expect(location.pathname).toBe("/");
});

test("concurrent browser tabs merge shared aliases instead of clobbering numbers", async () => {
  localStorage.setItem("mira.redact", "on");
  const closed = { ...unopened, actions: ["launch"] };
  const start = fleet({ accounts: [account("hero", closed)] });
  const { update } = await openDashboard("/", start);
  expect(names()).toEqual(["Account 1"]);

  // Another tab sees a temporary game tab, then mage and ranger, and updates shared storage.
  const tabA0 = savedAliases(start.instance) ?? NO_ALIASES;
  const tabA1 = learn(
    tabA0,
    fleet({ accounts: [account("hero", closed)], tabs: [row({ tabId: 9 })] }),
  );
  const both = fleet({
    accounts: [account("hero", closed), account("mage", closed), account("ranger", closed)],
  });
  const tabA2 = learn(tabA1, both);
  saveAliases(start.instance, tabA2);
  window.dispatchEvent(new StorageEvent("storage", { key: ALIASES_KEY }));

  await update(both);
  expect(names()).toEqual(["Account 1", "Account 3", "Account 4"]);
  const mageId = both.accounts[1]?.id;
  expect(mageId).toBeDefined();
  expect(mergeAliases(NO_ALIASES, savedAliases(start.instance)).accounts.get(mageId!)).toBe(3);

  unmount?.();
  document.body.replaceChildren();
  const { commands } = await openDashboard("/account/3", both);
  expect(heading()).toBe("Account 3");
  await press("Launch");
  expect(only(commands).body).toMatchObject({ type: "launch", accountId: "mage" });
});

test("with Redact on, schedule validation 409s stay readable while overlap 409s redact names", async () => {
  localStorage.setItem("mira.redact", "on");
  const { commands } = await openDashboard(`/setup/${BOSS}`, exposed());
  await openSchedule();
  const refuse = async (body: { error: string; overlap?: boolean }) => {
    await press("Save");
    await only(commands).answer(Response.json(body, { status: 409 }));
    commands.length = 0;
  };
  const validation = "Choose a script for this setup.";
  await refuse({ error: validation });
  expect(schedule()?.textContent).toContain(validation);

  expect(find(".start-time").getAttribute("aria-invalid")).toBe("false");

  const unsupported =
    "Mira can't read this version of schedules.json. Update Mira to change schedules.";
  await refuse({ error: unsupported, overlap: false });
  expect(schedule()?.textContent).toContain(unsupported);

  const error =
    "Canary Main is also in Canary Setup, which is scheduled to start at the same time.";
  await refuse({ error, overlap: true });
  expect(schedule()?.textContent).toContain(
    "Another setup with one of these accounts is scheduled to start at the same time.",
  );
  expect(find(".start-time").getAttribute("aria-invalid")).toBe("true");
  expect(leaks()).toBe(false);

  await press("Redact");
  await openSchedule();
  await refuse({ error, overlap: true });
  expect(schedule()?.textContent).toContain(error);
});

test("a paused tab does not overwrite a newer desktop instance's saved aliases on storage events", async () => {
  localStorage.setItem("mira.redact", "on");
  const oldFleet = fleet({ instance: "old-instance", accounts: [account("hero")] });
  const { drop } = await openDashboard("/", oldFleet);
  await drop();

  const newFleet = fleet({ instance: "new-instance", accounts: [account("mage")] });
  saveAliases(newFleet.instance, learn(NO_ALIASES, newFleet));
  const writes = vi.spyOn(Storage.prototype, "setItem");
  window.dispatchEvent(new StorageEvent("storage", { key: ALIASES_KEY }));
  await settle();

  expect(writes).not.toHaveBeenCalled();
  expect(savedAliases("new-instance")?.accounts.get(newFleet.accounts[0]!.id)).toBe(1);
});

test("Back across a Redact toggle keeps resolving the previous account, and missing accounts can leave", async () => {
  localStorage.setItem("mira.redact", "on");
  const two = fleet({ accounts: [account("canary"), account("other")] });
  await openDashboard("/", two);
  const first = [...document.querySelectorAll<HTMLElement>(".accounts a")][0];
  await follow(first, "Account 1");
  expect(location.pathname).toBe("/account/1");
  await follow(find('.sidebar a[href="/"]'), "Overview");
  const second = [...document.querySelectorAll<HTMLElement>(".accounts a")][1];
  await follow(second, "Account 2");
  expect(location.pathname).toBe("/account/2");

  await press("Redact");
  expect(location.pathname).toBe("/account/other");
  await goBack("Overview");
  await goBack("canary");
  expect(location.pathname).toBe("/account/canary");

  await press("Redact");
  expect(location.pathname).toBe("/account/1");
  history.pushState(null, "", "/account/deleted");
  window.dispatchEvent(new PopStateEvent("popstate"));
  await settle();
  expect(document.body.textContent).toContain("This tab closed.");
  expect(location.pathname).toBe("/");
  await follow(find('.sidebar a[href="/"]'), "Overview");
  expect(heading()).toBe("Overview");
});

const CLOSED = {
  ...unopened,
  login: "offline",
  revision: null,
  script: null,
  actions: ["launch", "run", "enqueue"],
};
const headerActions = () =>
  [...document.querySelectorAll(".overview .actions > .btn")].map((button) => button.textContent);
const barText = () => {
  const bar = document.querySelector(".bulk-bar");
  if (bar === null) return null;
  return [...bar.querySelectorAll('[role="status"], .btn')].map((each) => each.textContent.trim());
};
const pressIn = async (selector: string, name: string) => {
  const button = find(`${selector} .btn`, name);
  button.focus();
  button.click();
  await settle();
};
const box = (name: string) => find(".accounts [role='checkbox']", `Select ${name}`);
const ticked = () =>
  [...document.querySelectorAll(".accounts [role='checkbox'][aria-checked='true']")].map((each) =>
    each.ariaLabel?.replace("Select ", ""),
  );
const tickOn = async (...names: string[]) => {
  for (const name of names) box(name).click();
  await settle();
};
const shiftTick = async (name: string) => {
  box(name).dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, shiftKey: true }));
  box(name).click();
  await settle();
};

test("ticking accounts offers only what they can do, and Clear or Escape unticks them", async () => {
  await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby", { actions: ["close", "stop", "replace", "restart", "select_server"] }),
        account("jade", CLOSED),
      ],
    }),
  );
  expect(barText()).toBeNull();
  await tickOn("jade");
  expect(barText()).toEqual(["1 selected", "Log in", "Run…"]);
  await pressIn(".head-actions", "Select all");
  expect(ticked()).toEqual(["ruby", "jade"]);
  expect(barText()).toEqual([
    "2 selected",
    "Log in",
    "Run…",
    "Stop",
    "Restart",
    "Server…",
    "Close",
  ]);
  await pressIn(".head-actions", "Clear");
  expect([barText(), ticked()]).toEqual([null, []]);
  await tickOn("ruby");
  document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  await settle();
  expect([barText(), ticked()]).toEqual([null, []]);
});

test("Select all ticks the accounts a filter shows and leaves out the ones it hides", async () => {
  await openDashboard(
    "/",
    fleet({ accounts: [account("ruby"), account("jade", CLOSED), account("opal", CLOSED)] }),
  );
  await tickOn("ruby");
  await press("2 offline");
  expect(barText()).toBeNull();
  await tickOn("jade");
  await pressIn(".head-actions", "Select all");
  expect(ticked()).toEqual(["jade", "opal"]);
  expect(document.activeElement?.textContent).toBe("Clear");
});

test("on a phone the bar holds Select all and Clear and the header keeps its buttons", async () => {
  onPhone();
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("jade", CLOSED)] }));
  await tickOn("jade");
  expect(barText()).toEqual(["1 selected", "Select all", "Clear", "Log in", "Run…"]);
  expect(headerActions()).toEqual(["Stop all", "Run…"]);
});

test("Log in opens the closed accounts and signs the open ones back in with one request", async () => {
  const { commands, requests } = await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby"),
        account("bo", { ...failedLogin, tabId: 2 }),
        account("jade", CLOSED),
      ],
    }),
  );
  await tickOn("ruby", "bo", "jade");
  await pressIn(".bulk-bar", "Log in");
  expect(commands.map(({ body }) => body)).toMatchObject([
    { type: "login", tabId: 2 },
    { type: "launch", accountId: "jade" },
  ]);
  expect(requests()).toBe(1);
  for (const { answer } of commands) await answer(accepted());
  expect(barText()).toBeNull();
});

test("accounts ticked while Log in is on its way stay ticked", async () => {
  const { commands } = await openDashboard(
    "/",
    fleet({ accounts: [account("jade", CLOSED), account("opal", CLOSED), account("ruby")] }),
  );
  await tickOn("jade", "opal");
  await pressIn(".bulk-bar", "Log in");
  await tickOn("ruby");
  await commands[0]?.answer(accepted());
  await commands[1]?.answer(refused());
  expect(ticked()).toEqual(["opal", "ruby"]);
});

test("shift-click ticks every account up to the last one ticked", async () => {
  await openDashboard(
    "/",
    fleet({ accounts: ["ruby", "onyx", "jade", "opal"].map((name) => account(name)) }),
  );
  await tickOn("opal");
  await shiftTick("onyx");
  expect(ticked()).toEqual(["onyx", "jade", "opal"]);
  await tickOn("ruby");
  expect(ticked()).toEqual(["ruby", "onyx", "jade", "opal"]);
});

test("while accounts are ticked, clicking a name ticks it instead of opening the account", async () => {
  await openDashboard(
    "/",
    fleet({ accounts: ["ruby", "onyx", "jade", "opal"].map((name) => account(name)) }),
  );
  const click = async (name: string, how: MouseEventInit = {}) => {
    const event = new MouseEvent("click", {
      bubbles: true,
      cancelable: true,
      composed: true,
      detail: 1,
      ...how,
    });
    find(".accounts .nav-name", name).dispatchEvent(event);
    await settle();
    return heading();
  };
  await tickOn("ruby");
  expect(await click("jade")).toBe("Overview");
  expect(ticked()).toEqual(["ruby", "jade"]);
  await click("opal", { shiftKey: true });
  expect(ticked()).toEqual(["ruby", "jade", "opal"]);
  await click("jade");
  await click("opal");
  await click("ruby");
  expect(ticked()).toEqual([]);
  expect(await click("jade")).toBe("jade");
});

const GRID = ["ruby", "onyx", "jade", "opal", "topaz", "pearl"];
const dragAccounts = (names: readonly string[], end?: "drop" | "escape") => {
  const rows = [...document.querySelectorAll<HTMLElement>(".accounts > li")];
  const over = names.flatMap((name) => rows.filter((row) => row.contains(box(name))));
  return dragOver({ rows, view: ".pane", columns: 2 }, over, ticked, end);
};

test("dragging ticks the accounts it passes over and leaves the other column alone", async () => {
  await openDashboard("/", fleet({ accounts: GRID.map((name) => account(name)) }));
  expect(find(".accounts a[href='/account/ruby']").getAttribute("draggable")).toBe("false");
  expect(await dragAccounts(["ruby", "topaz", "opal", "jade"])).toEqual([
    ["ruby", "jade", "topaz"],
    ["ruby", "onyx", "jade", "opal"],
    ["ruby", "jade"],
  ]);
  expect([ticked(), heading()]).toEqual([["ruby", "jade"], "Overview"]);
  await dragAccounts(["jade", "opal"]);
  expect(ticked()).toEqual(["ruby"]);
  await shiftTick("pearl");
  expect(ticked()).toEqual(["ruby", "jade", "opal", "topaz", "pearl"]);
});

test("Escape during a drag puts the ticks back and keeps the ones from before", async () => {
  await openDashboard("/", fleet({ accounts: GRID.map((name) => account(name)) }));
  await tickOn("pearl");
  expect(await dragAccounts(["ruby", "opal"], "escape")).toEqual([
    ["ruby", "onyx", "jade", "opal", "pearl"],
  ]);
  expect(ticked()).toEqual(["pearl"]);
});

test("Enter on a name opens the account even while accounts are ticked", async () => {
  await openDashboard("/", fleet({ accounts: [account("ruby"), account("jade")] }));
  await tickOn("ruby");
  await follow(find(".accounts a[href='/account/jade']"), "jade");
});

test("closing asks first and keeps the accounts Mira refused ticked", async () => {
  const { commands } = await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby", { actions: ["close", "stop"] }),
        account("opal", { ...FREE, tabId: 2, actions: ["close", "run"] }),
        account("jade", CLOSED),
      ],
    }),
  );
  await tickOn("ruby", "opal", "jade");
  await pressIn(".bulk-bar", "Close");
  expect(asking()?.textContent).toContain("Close ruby and opal?");
  expect(asking()?.textContent).toContain("The games close and 1 script stops.");
  expect(commands).toEqual([]);
  const dialog = asking();
  await pressIn('[role="alertdialog"]', "Close accounts");
  expect(commands.map(({ body }) => body)).toMatchObject([
    { type: "close", target: { tabId: 1 } },
    { type: "close", target: { tabId: 2 } },
  ]);
  await commands[0]?.answer(accepted());
  await commands[1]?.answer(refused());
  expect(asking()).toBeNull();
  expect(dialog?.textContent).toContain("Close ruby and opal?");
  expect(ticked()).toEqual(["opal"]);
  expect(find(".toast-title").textContent).toBe("Couldn't close opal. Accounts changed.");
});

test("a refusal after Redact is turned on uses the hidden name", async () => {
  const { commands } = await openDashboard("/", fleet({ accounts: [account("canary", CLOSED)] }));
  await tickOn("canary");
  await pressIn(".bulk-bar", "Log in");
  await press("Redact");
  await only(commands).answer(refused());
  expect(find(".toast-title").textContent).toBe("Couldn't log in to Account 1. Accounts changed.");
  expect(leaks()).toBe(false);
});

test("a late server change leaves the next server list and its ticks alone", async () => {
  const actions = ["select_server"];
  const { commands } = await openDashboard(
    "/",
    fleet({ accounts: [account("ruby", { actions }), account("opal", { actions, tabId: 2 })] }),
    undefined,
    serversNamed("Artix", "Yorumi"),
  );
  await tickOn("ruby");
  await pressIn(".bulk-bar", "Server…");
  document.querySelectorAll<HTMLElement>(".server")[1]?.click();
  await settle();
  await pressIn('[role="dialog"]', "Close");
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  await tickOn("ruby", "opal");
  await pressIn(".bulk-bar", "Server…");
  await only(commands).answer(accepted());
  expect(find('[role="dialog"] .dialog-title').textContent).toBe("Change server on 1 account");
  expect(ticked()).toEqual(["opal"]);
});

test("closing sends only what the question described", async () => {
  const idle = { ...FREE, actions: ["close"] };
  const { commands, update } = await openDashboard(
    "/",
    fleet({ accounts: [account("opal", idle)] }),
  );
  await tickOn("opal");
  await pressIn(".bulk-bar", "Close");
  expect(asking()?.textContent).toContain("The game closes.");
  expect(asking()?.textContent).not.toContain("script stops");
  await update(
    fleet({
      revision: 2,
      accounts: [account("opal", { revision: 8, actions: ["close", "stop"] })],
    }),
  );
  await pressIn('[role="alertdialog"]', "Close tab");
  expect(only(commands).body).toMatchObject({ type: "close", target: { tabId: 1, revision: 7 } });
});

test("closing one account asks the same question from its page and the bulk bar", async () => {
  const snapshotDialog = () => ({
    title: find('[role="alertdialog"] .dialog-title').textContent,
    body: find('[role="alertdialog"] .dialog-body').textContent,
    buttons: [...document.querySelectorAll('[role="alertdialog"] button')].map(
      (button) => button.textContent,
    ),
  });
  const current = fleet({
    accounts: [
      account("ruby", { tabId: 1, actions: ["close", "stop"] }),
      account("jade", { ...FREE, tabId: 2, actions: ["close"] }),
    ],
  });
  await openDashboard("/", current);

  for (const [name, body] of [
    ["ruby", "The game closes and its script stops."],
    ["jade", "The game closes."],
  ] as const) {
    await tickOn(name);
    await pressIn(".bulk-bar", "Close");
    const fromBulk = snapshotDialog();
    await pressIn('[role="alertdialog"]', "Cancel");
    await press("Clear");

    await follow(find(`.accounts [href='/account/${name}']`), name);
    await pressIn(".account-actions", "Close");
    const fromPage = snapshotDialog();
    await pressIn('[role="alertdialog"]', "Cancel");
    await goBack("Overview");

    expect(fromBulk).toEqual({
      title: `Close ${name}?`,
      body,
      buttons: ["Cancel", "Close tab"],
    });
    expect(fromBulk).toEqual(fromPage);
  }
});

test("changing server moves only the ticked accounts that are somewhere else", async () => {
  const on = (server: string | null, tabId: number) => ({
    tabId,
    actions: ["select_server"],
    place: server === null ? null : { server, area: null, cell: null },
  });
  const { commands } = await openDashboard(
    "/",
    fleet({
      accounts: [
        account("ruby", on("Artix", 1)),
        account("opal", on("yorumi", 2)),
        account("pearl", on(null, 3)),
        account("onyx", on("Artix", 4)),
      ],
    }),
    undefined,
    serversNamed("Artix", "Yorumi"),
  );
  await tickOn("ruby", "opal", "pearl");
  await pressIn(".bulk-bar", "Server…");
  expect(find('[role="dialog"] .dialog-title').textContent).toBe("Change server on 3 accounts");
  const rows = [...document.querySelectorAll<HTMLElement>(".server")];
  expect(rows.map((row) => row.textContent)).toEqual(["Artix1 here542 ms", "Yorumi1 here542 ms"]);
  rows[1]?.click();
  await settle();
  expect(commands.map(({ body }) => body)).toMatchObject([
    { type: "select_server", server: "Yorumi", tabId: 1 },
    { type: "select_server", server: "Yorumi", tabId: 3 },
  ]);
  for (const { answer } of commands) await answer(accepted());
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  expect(barText()).toBeNull();
});

test("Stop all is offered only while a shown account can stop, and asks first", async () => {
  const { commands } = await openDashboard(
    "/",
    fleet({
      accounts: [account("ruby"), account("onyx", { tabId: 2 }), account("opal", FREE)],
    }),
  );
  expect(headerActions()).toEqual(["Stop all", "Run…"]);
  await press("1 idle");
  expect(headerActions()).toEqual(["Run…"]);
  await press("2 running");
  await press("Stop all");
  expect(asking()?.textContent).toContain("Stop 2 scripts?");
  await pressIn('[role="alertdialog"]', "Stop scripts");
  expect(commands.map(({ body }) => body)).toMatchObject([
    { type: "stop", target: { tabId: 1 } },
    { type: "stop", target: { tabId: 2 } },
  ]);
});

test("Run… takes the ticked accounts, or the free ones when none are ticked", async () => {
  await openDashboard(
    "/",
    fleet({ accounts: [account("ruby"), account("opal", FREE), account("jade", CLOSED)] }),
  );
  const starts = async (where: string) => {
    await pressIn(where, "Run…");
    const picked = pickedNames();
    await pressIn('[role="dialog"]', "Close");
    return picked;
  };
  expect(await starts(".actions")).toEqual(["opal"]);
  await press("1 offline");
  expect(await starts(".actions")).toEqual(["jade"]);
  await press("1 offline");
  await tickOn("ruby", "jade");
  expect(await starts(".bulk-bar")).toEqual(["ruby", "jade"]);
});

test("on a phone Run… skips ticked accounts that can't run", async () => {
  onPhone();
  await openDashboard(
    "/",
    fleet({ accounts: [account("ruby", { actions: ["stop"] }), account("opal", FREE)] }),
  );
  await tickOn("ruby");
  await pressIn(".actions", "Run…");
  expect(pickedNames()).toEqual(["opal"]);
});

test("the server list follows accounts that move while it's open", async () => {
  const on = (server: string) => ({
    actions: ["select_server"],
    place: { server, area: null, cell: null },
  });
  const { update } = await openDashboard(
    "/",
    fleet({ accounts: [account("ruby", on("Artix"))] }),
    undefined,
    serversNamed("Artix", "Yorumi"),
  );
  await tickOn("ruby");
  await pressIn(".bulk-bar", "Server…");
  const current = () =>
    [...document.querySelectorAll(".server")]
      .filter((row) => row.textContent.includes("Current"))
      .map((row) => row.querySelector(".server-name")?.textContent);
  expect(current()).toEqual(["Artix"]);
  await update(fleet({ revision: 2, accounts: [account("ruby", on("Yorumi"))] }));
  expect(current()).toEqual(["Yorumi"]);
});

test("ticks end with the setup they were made in and when Mira restarts", async () => {
  const start = fleet({
    accounts: [account("ruby"), account("opal", { tabId: 2 })],
    setups: [setup({ members: ["opal"] })],
  });
  const { update } = await openDashboard(`/setup/${DAILY}`, start);
  await tickOn("opal");
  expect(ticked()).toEqual(["opal"]);
  await follow(find('.sidebar a[href="/"]'), "Overview");
  expect(ticked()).toEqual([]);

  await tickOn("ruby");
  await pressIn(".bulk-bar", "Stop");
  expect(asking()).not.toBeNull();
  await update({ ...start, revision: start.revision + 1 });
  expect([ticked(), asking() === null]).toEqual([["ruby"], false]);
  await update(fleet({ instance: "restarted", accounts: [account("ruby")] }));
  expect([ticked(), asking()]).toEqual([[], null]);
});

test("ticking works on hidden names while Redact is on", async () => {
  localStorage.setItem("mira.redact", "on");
  const { commands } = await openDashboard(
    "/",
    fleet({ accounts: [account("canary", { actions: ["close"], script: null })] }),
  );
  await tickOn("Account 1");
  await pressIn(".bulk-bar", "Close");
  expect(asking()?.textContent).toContain("Close Account 1?");
  expect(leaks()).toBe(false);
  await pressIn('[role="alertdialog"]', "Close tab");
  expect(only(commands).body).toMatchObject({ type: "close", target: { tabId: 1 } });
  await only(commands).answer(refused());
  expect(find(".toast-title").textContent).toBe("Couldn't close Account 1. Accounts changed.");
});
