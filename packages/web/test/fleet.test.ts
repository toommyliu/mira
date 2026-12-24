import assert from "node:assert/strict";
import { test } from "node:test";

import { isSetupId } from "../src/api.ts";
import { blocked, fixOf, inScope, matches, members, setupOf } from "../src/fleet.ts";
import { hashOf, parseView } from "../src/route.ts";
import { DAILY, FARM, account, fleet, only, row, setup } from "./fixtures.ts";

test("lists saved accounts once, then manual tabs", () => {
  const current = fleet({
    accounts: [account("ana")],
    tabs: [row({ tabId: 4, title: "Alt" }), row({ tabId: null })],
  });
  assert.deepEqual(
    members(current).map((member) => [member.key.kind, member.name]),
    [
      ["account", "ana"],
      ["tab", "Alt"],
    ],
  );
});

test("a setup scope lists its accounts in fleet order with the status Mira gave them", () => {
  const current = fleet({
    accounts: [
      account("ana", { status: "done", statusLabel: "Done" }),
      account("bo"),
      account("cy", { status: "idle", statusLabel: "Idle" }),
    ],
    tabs: [row({ tabId: 4, title: "Alt" })],
    setups: [setup({ members: ["cy", "ana"], done: 1 })],
  });
  const { id } = only(current.setups);
  assert.deepEqual(
    inScope(members(current), current, { kind: "setup", id }).map((member) => [
      member.name,
      member.row.statusLabel,
    ]),
    [
      ["ana", "Done"],
      ["cy", "Idle"],
    ],
  );
  assert.deepEqual(
    inScope(members(current), current, { kind: "all" }).map((member) => member.name),
    ["ana", "bo", "cy", "Alt"],
  );
});

test("each blocker offers the fix the server allows", () => {
  const fix = (over: Record<string, unknown>) =>
    fixOf(only(fleet({ accounts: [account("ana", over)] }).accounts)).kind;
  const dialog = {
    kind: "dialog",
    label: "Script prompt",
    dialogId: 0,
    request: { op: "alert", message: "Hi", title: null },
  };
  assert.equal(fix({ status: "needsYou", blocker: dialog, actions: ["reply_dialog"] }), "reply");
  assert.equal(fix({ status: "needsYou", blocker: dialog, actions: [] }), "none");
  assert.equal(
    fix({ blocker: { kind: "chooseServer", label: "Choose server" }, actions: ["select_server"] }),
    "server",
  );
  assert.equal(
    fix({ blocker: { kind: "missingInput", label: "Missing input" }, actions: ["run"] }),
    "inputs",
  );
  const fixed = (over: Record<string, unknown>) =>
    fixOf(only(fleet({ accounts: [account("ana", over)] }).accounts));
  const loginFailed = { kind: "loginFailed", label: "Login failed" };
  assert.deepEqual(fixed({ blocker: loginFailed, actions: ["login", "restart"] }), {
    kind: "repair",
    action: "login",
  });
  assert.equal(fix({ blocker: loginFailed, actions: ["restart"] }), "none");
  const scriptError = { kind: "scriptError", label: "Script error" };
  assert.deepEqual(fixed({ blocker: scriptError, actions: ["restart", "run"] }), {
    kind: "repair",
    action: "restart",
  });
  assert.equal(fix({ blocker: scriptError, actions: ["run"] }), "retry");
  assert.equal(fix({ blocker: { kind: "prompt", label: "Script prompt" } }), "none");
  const current = only(
    fleet({ accounts: [account("ana", { status: "needsYou", blocker: null })] }).accounts,
  );
  assert.equal(blocked(current), true);
});

test("routes round-trip through the hash and reject junk", () => {
  for (const hash of ["#/", "#/setups", `#/setup/${FARM}`, "#/account/ana%20b", "#/tab/0"]) {
    assert.equal(hashOf(parseView(hash)), hash);
  }
  assert.deepEqual(parseView(`#/setup/${FARM}`), {
    kind: "overview",
    scope: { kind: "setup", id: FARM },
  });
  for (const hash of ["#/account/%E0", "#/setup/x", "#/setup/2", `#/setup/${FARM}0`]) {
    assert.deepEqual(parseView(hash), { kind: "overview", scope: { kind: "all" } }, hash);
  }
});

test("a setup link in uppercase opens that setup", () => {
  const current = fleet({
    accounts: [account("ana"), account("bo")],
    setups: [setup({ members: ["bo"] })],
  });
  const view = parseView(`#/setup/${DAILY.toUpperCase()}`);
  assert.deepEqual(view, { kind: "overview", scope: { kind: "setup", id: DAILY } });
  assert.ok(view.kind === "overview" && view.scope.kind === "setup");
  assert.equal(setupOf(current, view.scope.id)?.name, "Daily");
  assert.deepEqual(
    inScope(members(current), current, view.scope).map((member) => member.name),
    ["bo"],
  );
});

test("a setup's ID is a UUID", () => {
  for (const id of [FARM, FARM.toUpperCase()]) assert.equal(isSetupId(id), true, id);
  for (const id of [2, "2", "", "daily", FARM.slice(1), `${FARM} `, `{${FARM}}`]) {
    assert.equal(isSetupId(id), false, String(id));
  }
});

test("an account matches by name, username, status, script, place or class", () => {
  const [ana] = members(fleet({ accounts: [{ ...account("ana"), username: "storage7" }] }));
  assert.ok(ana);
  for (const query of ["ANA", "storage7", "running", "hunt", "artix", "rogue", " ana  hunt "])
    assert.equal(matches(ana, query), true, query);
  for (const query of ["bo", "ana idle"]) assert.equal(matches(ana, query), false, query);
});
