import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { parseBridge, readSources } from "./gen-bridge.ts";
import { generateSkua } from "./gen-skua.ts";
import { protocolModel, rust } from "./rust-requests.ts";

const bridge = parseBridge(await readSources());
const generated = await generateSkua(rust, bridge);

function change(file: string, from: string, to: string) {
  const source = rust(file);
  assert.ok(source.includes(from), `Missing ${from} in ${file}`);
  return (module: string) => (module === file ? source.replace(from, to) : rust(module));
}

test("the checked-in C# requests match the Rust and loader contracts", () => {
  assert.equal(
    readFileSync(new URL("../skua/Bot/Requests.g.cs", import.meta.url), "utf8"),
    generated,
  );
});

test("new private requests and nested wait conditions get typed constructors", async () => {
  const request = change(
    "skua/mod",
    "enum Request {",
    "enum Request { Lookup { item_id: i32, name: Option<String> },",
  );
  const condition = change(
    "skua/wait",
    "enum Condition {",
    "enum Condition { Ready { active: bool, initial: usize },",
  );
  const code = await generateSkua(
    (module) => (module === "skua/mod" ? request(module) : condition(module)),
    bridge,
  );
  assert.match(code, /Request SkuaLookup\(int itemId, string\? name = null\)/);
  assert.match(code, /domain = "skua", op = "lookup", itemId, name/);
  assert.match(
    code,
    /WaitCondition Ready\(bool active, long initial\) =>\s+new\(new \{ kind = "ready", active, initial \}\)/,
  );
});

test("losing a selected native operation or changing its wire rules fails generation", async () => {
  await assert.rejects(
    generateSkua(change("player", "WalkTo {", "WalkElsewhere {"), bridge),
    /Missing Rust operations: player.walkTo/,
  );
  const changed = change("player", "x: f64", '#[serde(deserialize_with = "custom")] x: f64');
  await assert.rejects(generateSkua(changed, bridge), /Unsupported serde rule.*WalkTo.x/);
  const wrapper = change(protocolModel, "struct Name(String)", "struct Name(i32)");
  await assert.rejects(
    generateSkua(wrapper, bridge),
    /Unsupported domain::arguments::Name newtype/,
  );
});

test("new loader exports stay private and missing supported callbacks fail generation", async () => {
  const callback = bridge.exports.find((entry) => entry.name === "skua.findAddedItem")!;
  const added = { ...callback, name: "skua.unreviewed" };
  assert.equal(
    await generateSkua(rust, { ...bridge, exports: [...bridge.exports, added] }),
    generated,
  );
  await assert.rejects(
    generateSkua(rust, {
      ...bridge,
      exports: bridge.exports.filter((entry) => entry !== callback),
    }),
    /Unknown Skua callback "skua.findAddedItem"/,
  );
  const duplicate = change(
    "skua/mod",
    '"skua.findAddedItem",',
    '"skua.findAddedItem", "skua.findAddedItem",',
  );
  await assert.rejects(generateSkua(duplicate, bridge), /sorted and unique/);
});
