import assert from "node:assert/strict";
import { test } from "node:test";

import { type BulkAction, bulkFailure, bulkOrder, bulkQuestion } from "../src/bulk.ts";
import { type Member, members } from "../src/fleet.ts";
import { account, fleet, only } from "./fixtures.ts";

const unopened = { tabId: null, revision: null };
const MIRA = fleet({
  accounts: [
    account("Ruby", { actions: ["close", "stop"] }),
    account("Onyx", { actions: ["close", "stop"] }),
    account("Jade", { actions: ["close"] }),
    account("Opal", { actions: ["close"] }),
    account("Bo", { ...unopened, actions: ["close", "stop"] }),
  ],
});
const POOL = members(MIRA);
const named = (...names: string[]) => POOL.filter(({ name }) => names.includes(name));

test("stopping says who stays logged in and who won't open", () => {
  const ask = (...names: string[]) => bulkQuestion("stop", named(...names));
  assert.deepEqual(ask("Ruby"), {
    title: "Stop Hunt on Ruby?",
    body: "Ruby stays logged in.",
    confirm: "Stop script",
  });
  assert.equal(ask("Ruby", "Onyx", "Bo").title, "Stop 3 scripts?");
  assert.equal(
    ask("Ruby", "Onyx", "Bo").body,
    "Ruby and Onyx stay logged in. 1 account won't open.",
  );
  assert.equal(ask("Bo").body, "1 account won't open.");
});

test("stopping counts only playing queues with scripts left to run", () => {
  const waiting = [{ id: 1, index: 0, scriptId: null, name: "Hunt" }];
  const list = members(
    fleet({
      accounts: [
        account("Ruby", { queue: { paused: false, waiting } }),
        account("Onyx", { queue: { paused: true, waiting } }),
      ],
    }),
  );
  assert.equal(bulkQuestion("stop", list).body, "Ruby and Onyx stay logged in. 1 queue pauses.");
});

test("closing names a few accounts, counts many, and says what stops", () => {
  const ask = (...names: string[]) => bulkQuestion("close", named(...names));
  assert.deepEqual(ask("Jade"), {
    title: "Close Jade?",
    body: "The game closes.",
    confirm: "Close tab",
  });
  assert.equal(ask("Ruby").body, "The game closes and its script stops.");
  assert.equal(ask("Jade", "Opal").body, "The games close.");
  assert.deepEqual(ask("Bo"), {
    title: "Cancel launch for Bo?",
    body: "Bo won't open.",
    confirm: "Cancel launch",
  });
  assert.deepEqual(ask("Ruby", "Jade", "Opal"), {
    title: "Close Ruby, Jade and Opal?",
    body: "The games close and 1 script stops.",
    confirm: "Close accounts",
  });
  assert.equal(ask("Ruby", "Onyx", "Jade", "Opal", "Bo").title, "Close 5 accounts?");
  assert.equal(
    ask("Ruby", "Onyx", "Jade", "Opal", "Bo").body,
    "The games close and 2 scripts stop. 1 account won't open.",
  );
});

test("a failure names a few accounts and counts many", () => {
  const say = (action: BulkAction, failed: readonly Member[]) =>
    bulkFailure(action, failed, "Accounts changed.");
  assert.equal(
    say("close", named("Ruby", "Jade")),
    "Couldn't close Ruby and Jade. Accounts changed.",
  );
  assert.equal(
    say("select_server", POOL),
    "Couldn't change server on 5 accounts. Accounts changed.",
  );
});

test("changing server skips an account already there and still asks for one that got busy", () => {
  const ruby = only(named("Ruby"));
  const to = (server: string) => bulkOrder({ action: "select_server", server }, ruby, MIRA);
  assert.equal(to("Artix"), null);
  assert.deepEqual(to("Yorumi"), {
    type: "select_server",
    server: "Yorumi",
    tabId: ruby.row.tabId,
    revision: ruby.row.revision,
  });
});

test("an account that already stopped isn't stopped again", () => {
  assert.equal(bulkOrder({ action: "stop" }, only(named("Jade")), MIRA), null);
  assert.equal(bulkOrder({ action: "stop" }, only(named("Ruby")), MIRA)?.type, "stop");
});
