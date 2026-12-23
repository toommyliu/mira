import { settle } from "@ui-sdk/core/testing";
import { createAgent } from "@ui-sdk/solid/agent";
import { type JSX, render } from "@solidjs/web";
import { Show, createSignal } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { AccountView } from "../src/account.tsx";
import type { Fleet } from "../src/api.ts";
import type { Order } from "../src/commands.ts";
import { type Member, members } from "../src/fleet.ts";
import { emptyLog } from "../src/log.ts";
import { Overview } from "../src/overview.tsx";
import { RunDialog } from "../src/run.tsx";
import { type Remote, RemoteContext } from "../src/ui.tsx";
import { account, fleet, live, only, token } from "./fixtures.ts";

const agent = createAgent();

const LIBRARY = {
  sources: [],
  recents: ["farm"],
  entries: ["hunt", "farm"].map((id) => ({
    id,
    source: null,
    folder: "Bosses",
    name: id === "hunt" ? "Hunt Ultra" : "Farm gold",
    description: null,
    tags: [],
    kind: "typescript",
    presets: [],
  })),
};
const input = { group: null, description: null };
const INPUTS = {
  kind: "typescript",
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
          ? { ...INPUTS, current: path.includes("/farm/") ? { kills: 12 } : {} }
          : LIBRARY,
      ),
    ),
  );
});
afterEach(() => {
  unmount?.();
  unmount = undefined;
  document.body.replaceChildren();
});

function show(start: Fleet, view: (list: () => Member[]) => JSX.Element) {
  const [current, setCurrent] = createSignal(start);
  const orders: Order[] = [];
  const list = () => members(current());
  const send = (order: Order) => {
    orders.push(order);
    return Promise.resolve({ kind: "ok" as const, setupId: null });
  };
  const remote: Remote = {
    token,
    link: () => live,
    fleet: current,
    members: list,
    now: () => 0,
    blocked: () => null,
    send,
    act: send,
    report() {},
    go() {},
    signOut() {},
  };
  const root = document.body.appendChild(document.createElement("div"));
  unmount = render(() => <RemoteContext value={remote}>{view(list)}</RemoteContext>, root);
  return { orders, update: setCurrent };
}

function find<T extends HTMLElement>(selector: string, name?: string): T {
  return only(
    [...document.querySelectorAll<T>(selector)].filter(
      (element) =>
        name === undefined || (element.ariaLabel ?? element.textContent)?.trim() === name,
    ),
  );
}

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
            frozen: false,
          })),
        },
        actions: ["stop", "move_queued", "remove_queued"],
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
  <RunDialog request={{ kind: "scope", scope: { kind: "all" } }} onClose={() => {}} />
);

async function act(...steps: [ref: string, action: string, ...args: unknown[]][]) {
  const done = await agent.act({
    steps: steps.map(([ref, action, ...args]) => ({ ref, action, args })),
  });
  expect(done.error).toBeUndefined();
  await settle();
}

const customInputs = () => act(["Inputs", "setValue", "custom"]);

test("an agent can fill in and send a run", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby"), account("onyx")] }), dialog);
  await settle();
  await act(["Script library", "setValue", { id: "hunt", recent: false }]);
  await customInputs();

  for (const entry of agent.snapshot().filter((each) => !each.offPage)) {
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
      type: "replace",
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
  await customInputs();
  const boss = find<HTMLInputElement>("input[type=text], input:not([type])");
  boss.focus();
  boss.blur();
  await settle();
  const described = (boss.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent);
  expect(described).toContain("Enter Boss");
  expect(boss.getAttribute("aria-invalid")).toBe("true");
});

test("a number stays as typed and doesn't carry over to another script", async () => {
  const { orders } = show(fleet({ accounts: [account("ruby")] }), dialog);
  await settle();
  const kills = () => find<HTMLInputElement>("input[type=number]").value;
  await act(
    ["Accounts", "setValue", ["account:ruby"]],
    ["Script library", "setValue", { id: "hunt", recent: false }],
  );
  await customInputs();
  await act(["Boss", "setValue", "Nulgath"]);
  for (const typed of ["0", "0.0", "0.05"]) {
    await act(["Kills", "setValue", typed]);
    expect(kills()).toBe(typed);
  }
  await act(["Run on 1 account", "press"]);

  await act(["Script library", "setValue", { id: "farm", recent: false }]);
  await customInputs();
  expect(kills()).toBe("12");
  await act(["Boss", "setValue", "Nulgath"], ["Run on 1 account", "press"]);
  expect(orders).toMatchObject([
    { scriptId: "hunt", inputs: { values: { kills: 0.05 } } },
    { scriptId: "farm", inputs: { values: { kills: 12 } } },
  ]);
});

test("focus follows an account between the cards and the list that needs attention", async () => {
  const link = () => document.querySelector(".overview [href='#/account/ruby']");
  const { update } = show(fleet({ accounts: [account("ruby")] }), () => (
    <Overview scope={{ kind: "all" }} onRun={() => {}} onEditSetup={() => {}} />
  ));
  await settle();
  const card = link();
  if (card instanceof HTMLElement) card.focus();
  update(fleet({ accounts: [account("ruby", { status: "needsYou" })] }));
  await settle();
  expect(link()).not.toBe(card);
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
  find("button", "Run on 0 accounts").focus();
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
