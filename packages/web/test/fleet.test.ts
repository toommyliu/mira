import assert from "node:assert/strict";
import { test } from "node:test";

import { blocked, fixOf, inScope, members } from "../src/fleet.ts";
import { hashOf, parseView } from "../src/route.ts";
import { account, fleet, only, row } from "./fixtures.ts";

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

test("a setup scope follows the setup's member order", () => {
  const current = fleet({
    accounts: [account("ana"), account("bo"), account("cy")],
    setups: [
      {
        id: 2,
        name: "Daily",
        script: null,
        summary: null,
        members: [
          { accountId: "cy", done: false, assignment: null },
          { accountId: "ana", done: false, assignment: null },
        ],
        launch: { grid: false, newWindow: false },
        running: 0,
        waiting: 0,
        done: 0,
        needsYou: 0,
        failed: 0,
        started: null,
        finished: null,
        elapsedMs: null,
        primary: "continue",
        startOver: false,
        revision: null,
        planned: null,
      },
    ],
  });
  const setup = only(current.setups);
  assert.deepEqual(
    inScope(members(current), current, { kind: "setup", id: setup.id }).map(
      (member) => member.name,
    ),
    ["cy", "ana"],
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
  assert.equal(
    fix({ blocker: { kind: "loginFailed", label: "Login failed" }, actions: ["restart"] }),
    "repair",
  );
  assert.equal(fix({ blocker: { kind: "prompt", label: "Script prompt" } }), "none");
  const current = only(
    fleet({ accounts: [account("ana", { status: "needsYou", blocker: null })] }).accounts,
  );
  assert.equal(blocked(current), true);
});

test("routes round-trip through the hash and reject junk", () => {
  for (const hash of ["#/", "#/setup/0", "#/account/ana%20b", "#/tab/0"]) {
    assert.equal(hashOf(parseView(hash)), hash);
  }
  assert.deepEqual(parseView("#/account/%E0"), { kind: "overview", scope: { kind: "all" } });
  assert.deepEqual(parseView("#/setup/x"), { kind: "overview", scope: { kind: "all" } });
});
