import assert from "node:assert/strict";
import { test } from "node:test";

import { matches, members } from "../src/fleet.ts";
import { place } from "../src/facts.ts";
import { NO_ALIASES, learn, mapName, mergeAliases, redacted } from "../src/redact.ts";
import { type View, parseRoute, pathOf, viewOf } from "../src/route.ts";
import { DAILY, FARM, account, fleet, only, row, setup } from "./fixtures.ts";

const canary = () =>
  fleet({
    accounts: [
      {
        ...account("canarymain", {
          tabId: 2,
          title: "Canary Main",
          setup: "Canary Setup",
          place: { server: "Artix", area: "battleon-4242", cell: "Enter" },
        }),
        name: "Canary Main",
        preferredServer: "Artix",
      },
      { ...account("canaryalt", { tabId: null, place: null }), name: "Canary Alt" },
    ],
    tabs: [
      row({ tabId: 9, title: "Canary Tab", place: { server: "Twig", area: "yulgar", cell: null } }),
    ],
    setups: [setup({ id: FARM, name: "Canary Setup", members: ["canarymain"] }), setup()],
  });

test("saved accounts are numbered first, manual tabs continue the count, and setups count apart", () => {
  const current = canary();
  const shown = redacted(current, learn(NO_ALIASES, current));
  assert.deepEqual(
    members(shown).map((member) => member.name),
    ["Account 1", "Account 2", "Account 3"],
  );
  assert.deepEqual(
    shown.setups.map((each) => each.name),
    ["Setup 1", "Setup 2"],
  );
});

test("an alias stays with its account while others come, go and move", () => {
  const first = canary();
  const known = learn(NO_ALIASES, first);
  const later = fleet({
    accounts: [account("newcomer"), account("canaryalt")],
    tabs: [row({ tabId: 12 }), row({ tabId: 9 })],
    setups: [setup()],
  });
  const aliases = learn(known, later);
  assert.deepEqual(
    members(redacted(later, aliases)).map((member) => member.name),
    ["Account 4", "Account 2", "Account 5", "Account 3"],
  );
  assert.equal(redacted(later, aliases).setups[0]?.name, "Setup 2");
  assert.equal(learn(aliases, later), aliases);
});

test("only ids survive of who, and only the room number goes from where", () => {
  const current = canary();
  const shown = redacted(current, learn(NO_ALIASES, current));
  const text = JSON.stringify(shown, (key, value: unknown) =>
    key === "id" || key === "members" ? undefined : value,
  );
  assert.doesNotMatch(text, /canary/i);
  assert.doesNotMatch(text, /4242/);
  assert.deepEqual(
    members(shown).map((member) => place(member.row)),
    ["Artix · Battleon · Enter", null, "Twig · Yulgar"],
  );
  assert.deepEqual(
    shown.accounts.map(({ id, tabId, revision, actions }) => ({ id, tabId, revision, actions })),
    current.accounts.map(({ id, tabId, revision, actions }) => ({ id, tabId, revision, actions })),
  );
  assert.deepEqual(
    shown.setups.map(({ id, members }) => ({ id, members })),
    current.setups.map(({ id, members }) => ({ id, members })),
  );
});

test("search finds an account by its alias and not by anything Redact hides", () => {
  const current = canary();
  const listed = members(redacted(current, learn(NO_ALIASES, current)));
  const found = (query: string) =>
    listed.filter((member) => matches(member, query)).map((member) => member.name);
  assert.deepEqual(found("account 1"), ["Account 1"]);
  assert.deepEqual(found("artix"), ["Account 1"]);
  for (const query of ["canary", "canarymain", "4242"]) assert.deepEqual(found(query), [], query);
});

test("map names drop the room number and start with a capital", () => {
  const cases: [area: string, shown: string][] = [
    ["battleon-12345", "Battleon"],
    ["house-98765", "House"],
    ["yulgar", "Yulgar"],
    ["Battleon", "Battleon"],
    ["doom-wood", "Doom-wood"],
    ["tercessuinotlim-1-2", "Tercessuinotlim-1"],
    ["-42", "-42"],
    ["bludrut-", "Bludrut-"],
    ["", ""],
  ];
  for (const [area, shown] of cases) assert.equal(mapName(area), shown, area);
});

test("while Redact is on an account's address is its alias number", () => {
  const current = canary();
  const aliases = learn(NO_ALIASES, current);
  const { id } = only(current.accounts.filter((each) => each.name === "Canary Main"));
  const main: View = { kind: "member", key: { kind: "account", id } };
  assert.equal(pathOf(main, aliases), "/account/1");
  assert.equal(pathOf(main, null), "/account/canarymain");
  const { tabId } = only(current.tabs);
  assert.ok(tabId !== null);
  assert.equal(pathOf({ kind: "member", key: { kind: "tab", tabId } }, aliases), "/tab/9");
  const daily = only(current.setups.filter((each) => each.name === "Daily")).id;
  assert.equal(
    pathOf({ kind: "overview", scope: { kind: "setup", id: daily } }, aliases),
    `/setup/${DAILY}`,
  );

  const route = parseRoute("/account/1", true);
  assert.deepEqual(route, { kind: "alias", number: 1 });
  assert.deepEqual(viewOf(route, aliases), main);
  assert.deepEqual(viewOf(route, NO_ALIASES), { kind: "overview", scope: { kind: "all" } });
  assert.deepEqual(viewOf(parseRoute("/account/3", true), aliases), {
    kind: "overview",
    scope: { kind: "all" },
  });
  assert.deepEqual(parseRoute("/account/1", false), {
    kind: "member",
    key: { kind: "account", id: "1" },
  });
  assert.deepEqual(parseRoute("/account/canarymain", true), main);
});

test("merging aliases preserves shared assignments and rejects conflicting numbers", () => {
  const start = fleet({ accounts: [account("hero")] });
  const tabA0 = learn(NO_ALIASES, start);
  const tabA1 = learn(tabA0, fleet({ accounts: [account("hero")], tabs: [row({ tabId: 9 })] }));
  const both = fleet({
    accounts: [account("hero"), account("mage"), account("ranger")],
  });
  const shared = learn(tabA1, both);
  const staleLocal = learn(tabA0, both);
  const merged = mergeAliases(staleLocal, shared);
  const [hero, mage, ranger] = both.accounts;
  assert.ok(hero && mage && ranger);
  assert.equal(merged.accounts.get(hero.id), 1);
  assert.equal(merged.accounts.get(mage.id), 3);
  assert.equal(merged.accounts.get(ranger.id), 4);
  assert.equal(merged.nextAccount, 5);
});
