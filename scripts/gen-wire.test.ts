import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { start } from "../packages/mira/src/bootstrap.ts";
import { Bank, House, Inventory, TempInventory } from "../packages/mira/src/mira.ts";
import { connect, deliver } from "../packages/mira/src/native.ts";
import type { WireArgs } from "../packages/mira/src/wire.generated.ts";
import { generateWire, requestTuples, serdeVariants } from "./gen-wire.ts";

type WireCall = {
  [D in keyof WireArgs]: [domain: D, ...WireArgs[D]];
}[keyof WireArgs];

const request = (body: string) => `
  #[serde(
      tag = "op", rename_all = "camelCase",
      rename_all_fields = "camelCase", deny_unknown_fields,
  )]
  pub(crate) enum Request { ${body} }
`;

test("unit and struct variants keep their operation and argument names together", () => {
  const source = `
    /* ${request("Ignored,")} */
    const TEXT: &str = r#"${request("Ignored,")}"#;
    ${request(`
      IsOpen,
      Swap {
        inventory_query: ItemQuery, // bank_query: String,
        bank_query: ItemQuery,
      },
      Equip { wear: Option<bool> }
    `)}
  `;
  assert.deepEqual(requestTuples(source, "Request"), [
    '[op: "isOpen"]',
    '[op: "swap", args: { inventoryQuery: ItemQuery; bankQuery: ItemQuery }]',
    '[op: "equip", args?: { wear?: boolean | null | undefined }]',
  ]);
});

test("only the module's own request enum defines its operations", () => {
  const nested = `mod other { ${request("Other")} }`;
  const source = `
    ${nested}
    const QUOTE: char = '"';
    const OPEN: char = '{';
    ${request("Set { r#type: String }")}
  `;
  assert.deepEqual(requestTuples(source, "Request"), ['[op: "set", args: { type: string }]']);
  assert.throws(() => requestTuples(nested, "Request"), /Request/);
  assert.throws(() => requestTuples(request("One") + request("Two"), "Request"), /Request/);
});

test("unsupported serde rules, variants and field types never produce a partial contract", () => {
  for (const source of [
    request("Items").replace('"op"', '"action"'),
    request("Items").replace("rename_all_fields", "rename_fields"),
    '#[serde(from = "Other")]' + request("Items"),
    request('Items, #[serde(rename = "item")] Get'),
    request("Items, Get(ItemQuery)"),
    request("Items, Get { #[serde(default)] query: ItemQuery }"),
    request("Items, Get { query: OtherQuery }"),
  ]) {
    assert.throws(() => requestTuples(source, "Request"), /Request/);
  }
});

test("the SDK wire types match the Rust requests", async () => {
  assert.equal(
    readFileSync(new URL("../packages/mira/src/wire.generated.ts", import.meta.url), "utf8"),
    await generateWire(),
    "Run pnpm gen:wire",
  );
});

test("item queries, inventory pools and enhancement slots match the SDK aliases", () => {
  const sdk = readFileSync(new URL("../packages/mira/src/mira.ts", import.meta.url), "utf8");
  const inventory = readFileSync(new URL("../src/domain/inventory.rs", import.meta.url), "utf8");
  const enhancements = readFileSync(
    new URL("../src/domain/enhancements.rs", import.meta.url),
    "utf8",
  );

  function members(name: string) {
    const alias = sdk.match(new RegExp(`^export type ${name}\\s*=\\s*([^;]+);`, "m"))?.[1];
    assert.ok(alias, `Missing SDK alias ${name}`);
    return alias
      .split("|")
      .map((part) => part.trim())
      .filter(Boolean)
      .sort();
  }

  const queries = serdeVariants(inventory, "ItemQuery", ["untagged"]).map((variant) => {
    if (/^\w+\(String\)$/.test(variant)) return "string";
    const key = variant.match(/^\w+\{#\[serde\(rename="(\w+)"\)\]\w+:i32,?\}$/)?.[1];
    assert.ok(key, `Unsupported ItemQuery variant ${variant}`);
    return `{ readonly ${key}: number }`;
  });
  assert.deepEqual(queries.sort(), members("ItemQuery"));

  for (const [source, name, alias] of [
    [inventory, "Pool", "InventoryPool"],
    [enhancements, "Slot", "EnhancementSlot"],
  ] as const) {
    const values = serdeVariants(source, name, ['rename_all="lowercase"']).map((variant) =>
      JSON.stringify(variant.replace(/^#\[default\]/, "").toLowerCase()),
    );
    assert.deepEqual(values.sort(), members(alias));
  }
});

test("item amounts and equipment options reach the native host under their wire keys", async () => {
  const requests: unknown[] = [];
  connect({
    call(id, request) {
      requests.push(JSON.parse(request));
      queueMicrotask(() => deliver(id, '{"ok":true}'));
    },
    cancel: () => assert.fail(),
    ask: () => assert.fail(),
    dismiss: () => assert.fail(),
    status: () => assert.fail(),
  });

  function* script() {
    const options = { wear: true, label: "Weapon" };
    yield* Inventory.contains("Gem", 2);
    yield* TempInventory.contains({ name: "Scale", quantity: 3 });
    yield* Bank.contains({ itemId: 4, quantity: 5 });
    yield* House.contains({ name: "Chair", quantity: 6 }, 7);
    yield* Inventory.equip("Blade", options);
    yield* Inventory.equipByEnhancement({ enhancement: "lucky" });
    yield* Inventory.equipByEnhancement(
      { enhancement: "forge", special: "vim", slot: "helm" },
      { wear: false },
    );
  }

  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  const expected = [
    ["inventory", "contains", { query: "Gem", quantity: 2 }],
    ["tempInventory", "contains", { query: "Scale", quantity: 3 }],
    ["bank", "contains", { query: { itemId: 4 }, quantity: 5 }],
    ["house", "contains", { query: "Chair", quantity: 7 }],
    ["inventory", "equip", { query: "Blade", wear: true }],
    ["inventory", "equipByEnhancement", { enhancement: "lucky" }],
    [
      "inventory",
      "equipByEnhancement",
      { enhancement: "forge", special: "vim", slot: "helm", wear: false },
    ],
  ] satisfies WireCall[];
  assert.deepEqual(
    requests,
    expected.map(([domain, op, args]) => ({ domain, op, ...args })),
  );
});
