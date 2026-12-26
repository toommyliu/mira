import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { type Bridge, parseBridge, readSources, rustExports } from "./gen-bridge.ts";

const bans = (file: string) =>
  new Map(
    readFileSync(new URL(file, import.meta.url), "utf8")
      .split("\n")
      .filter((line) => line.trimStart().startsWith("{ path"))
      .map((line): [method: string, reason: string] => {
        const [, method, reason] =
          line.match(/^\s*\{ path = "([^"]+)", reason = "(.+)" \},$/) ?? [];
        assert.ok(method && reason, `Invalid method ban in ${file}: ${line}`);
        return [method, reason];
      }),
  );

const workspace = bans("../clippy.toml");
const generated = "mira::bridge::generated::";

test("crates/ui shares the workspace bans outside the app's private bridge", () => {
  const ui = bans("../crates/ui/clippy.toml");
  assert.deepEqual(
    [...workspace.keys()].filter((ban) => !ban.startsWith(generated) && !ui.has(ban)),
    [],
  );
});

// Skua encodes whole lists as strings, even for singular names like GetPlayerAura.
const singleSkuaValues = new Set([
  "skua.attackPlayer",
  "skua.canUseSkill",
  "skua.GetAuraRuleStacks",
  "skua.getTargetMonster",
  "skua.globalCooldownRemaining",
  "skua.HasAnyActiveAura",
  "skua.hasInventoryCategories",
  "skua.inventoryHasSpaceFor",
  "skua.inventoryPool",
  "skua.isFavoriteItem",
  "skua.isKicked",
  "skua.isLoggedIn",
  "skua.mapTitle",
  "skua.rejectExcept",
]);

const embeddedLists = new Set([
  "combat.getSnapshot",
  "flash.selectArrayObjects",
  "shops.getShop",
  "world.getAvailableMonstersHere",
  "world.getJumpChoices",
]);

function unguardedLists(bridge: Bridge, banned: ReadonlyMap<string, string>) {
  return rustExports(bridge).flatMap(({ name, returnType, module, rustName, location }) => {
    const skuaList = module === "skua" && returnType === "String" && !singleSkuaValues.has(name);
    if (returnType !== "Array" && !skuaList && !embeddedLists.has(name)) return [];
    if (name === "player.getPosition") return []; // A fixed [x, y] pair.
    const path = `${generated}${module}::${rustName}`;
    return /\buse (domain|bridge)::\w+::\w+/.test(banned.get(path) ?? "")
      ? []
      : [`${path} (${location})`];
  });
}

test("every list getter has a Clippy ban naming a targeted read", async () => {
  const bridge = parseBridge(await readSources());
  const names = new Set(bridge.exports.map((entry) => entry.name));
  const classified = new Set([...singleSkuaValues, ...embeddedLists]);
  assert.deepEqual([...classified.difference(names)], [], "Update renamed bridge exports");
  const missing = unguardedLists(bridge, workspace);
  assert.ok(
    !missing.length,
    "Add a ban to clippy.toml naming the cheaper read\n" + missing.join("\n"),
  );
});

test("a new list export needs a specific alternative under its generated name", () => {
  const bridge = parseBridge([
    {
      path: "Bank.as",
      text: `[BridgeNamespace("sampleBank")]
public class Bank {
  [BridgeExport("allRows")]
  public static function exportItems():Array { return []; }
  [BridgeExport]
  public static function contains(ids:Array):Boolean { return false; }
}`,
    },
    {
      path: "Skua.as",
      text: `[BridgeNamespace("skua")]
public class Skua {
  [BridgeExport]
  public static function roster():String { return "[]"; }
}`,
    },
  ]);
  const path = generated + "sample_bank::all_rows";
  const roster = generated + "skua::roster";
  const missing = [path + " (Bank.as:4)", roster + " (Skua.as:4)"];
  const banned = new Map<string, string>();
  assert.deepEqual(unguardedLists(bridge, banned), missing);
  banned.set(path, "expensive");
  assert.deepEqual(unguardedLists(bridge, banned), missing);
  banned.set(path, "reads every row, use domain::bank::item for one");
  banned.set(roster, "reads all players, use domain::players::get for one");
  assert.deepEqual(unguardedLists(bridge, banned), []);
});
