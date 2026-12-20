import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { start } from "../packages/mira/src/bootstrap.ts";
import * as Fs from "../packages/mira/src/fs.ts";
import * as Http from "../packages/mira/src/http.ts";
import {
  Bank,
  Combat,
  Events,
  Flash,
  House,
  Inventory,
  Quests,
  Script,
  Settings,
  TempInventory,
} from "../packages/mira/src/mira.ts";
import { connect, deliver } from "../packages/mira/src/native.ts";
import type { WireArgs } from "../packages/mira/src/wire.generated.ts";
import { generateWire, requestTuples, serdeVariants } from "./gen-wire.ts";

type Domain = Exclude<keyof WireArgs, "http">;

type WireCall = {
  [D in Domain]: [domain: D, ...WireArgs[D]];
}[Domain];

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

test("renamed fields, defaults, nested options and collections preserve their JSON shapes", () => {
  const source = request(`
    Store {
      #[serde(rename = "type")] kind: String,
      #[serde(default)] temporary: bool,
      #[serde(default, deserialize_with = "present")] name: Option<Option<String>>,
      #[serde(default, deserialize_with = "rounded")] delay_ms: Option<u32>,
      rows: Vec<HashMap<String, Option<serde_json::Value>>>,
      pairs: Option<Vec<(String, bool)>>,
    }
  `);
  assert.deepEqual(requestTuples(source, "Request"), [
    '[op: "store", args: { type: string; temporary?: boolean | undefined; name?: string | null | undefined; delayMs?: number | null | undefined; rows: ReadonlyArray<Readonly<Record<string, Json | null>>>; pairs?: ReadonlyArray<readonly [string, boolean]> | null | undefined }]',
  ]);
});

test("boxed structs use the fields and serde rules of the payload", () => {
  const farm = `
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    pub(crate) struct Farm {
      pub(crate) monster: MonsterQuery,
      pub(crate) skill_interval_ms: Option<u64>,
    }
  `;
  const source = request("Farm(Box<Farm>)") + farm;
  assert.deepEqual(requestTuples(source, "Request"), [
    '[op: "farm", args: { monster: MonsterQuery; skillIntervalMs?: number | null | undefined }]',
  ]);
  assert.throws(() => requestTuples(source.replace("Option<u64>", "Other"), "Request"), /Farm/);
});

test("unsupported serde rules, variants and field types never produce a partial contract", () => {
  for (const source of [
    request("Items").replace('"op"', '"action"'),
    request("Items").replace("rename_all_fields", "rename_fields"),
    '#[serde(from = "Other")]' + request("Items"),
    request('Items, #[serde(rename = "item")] Get'),
    request("Items, Get(ItemQuery)"),
    request("Items, Get { #[serde(skip)] query: ItemQuery }"),
    request('Items, Get { #[serde(default, deserialize_with = "other")] value: Option<u32> }'),
    request("Items, Get { values: Vec<HashMap<String, Other>> }"),
    request("Items, Get { values: HashMap<i32, String> }"),
    request("Items, Get { #[serde(flatten)] extra: String }"),
    request('Items, Get { #[serde(rename = "key")] name: String, key: bool }'),
    request("Items, Get { op: String }"),
    request("Items, Get { domain: String }"),
    request("Items, Get { query: OtherQuery }"),
  ]) {
    assert.throws(() => requestTuples(source, "Request"), /Request/);
  }
});

const scriptRequest = (body: string) => `
  #[serde(tag = "domain", rename_all = "camelCase")]
  enum ScriptRequest { ${body} }
`;

test("ScriptRequest discovers new domains and rejects unknown variants and serde rules", async () => {
  const generate = (calls: string) =>
    generateWire((module) => (module === "calls" ? scriptRequest(calls) : request("Ping")));
  const code = await generate("NewDomain(new_domain::Request), #[serde(skip)] Skua(skua::Request)");
  assert.match(code, /newDomain: \[op: "ping"\]/);
  assert.doesNotMatch(code, /skua/);
  for (const variant of [
    "Unknown",
    "Other(Request)",
    "#[serde(skip)] Other(other::Request)",
    '#[serde(rename="other")] Alias(other::Request)',
  ]) {
    await assert.rejects(generate(`NewDomain(new_domain::Request), ${variant}`), /ScriptRequest/);
  }
});

test("a registry alias flattens its own patch and derives enum values", async () => {
  const sources = new Map([
    ["calls", scriptRequest("Registry(environment::DropRequest)")],
    [
      "environment",
      `
      ${request("Configure(Change<P>)").replace("enum Request", "enum ItemRequest<P>")}
      pub(crate) type DropRequest = ItemRequest<DropPatch>;
    `,
    ],
    [
      "automation",
      `
      #[serde(deny_unknown_fields)]
      struct Change<P> {
        #[serde(default)] pub(super) temporary: bool,
        #[serde(flatten)] pub(super) patch: P,
      }
    `,
    ],
    [
      "../automation/config",
      `
      #[serde(rename_all="camelCase", deny_unknown_fields)]
      struct DropPatch { render_mode: Option<RenderingMode> }
    `,
    ],
    [
      "../automation/game_settings",
      '#[serde(rename_all="kebab-case")] enum RenderingMode { Full, InterfaceOnly }',
    ],
  ]);
  const generate = () =>
    generateWire((module) => {
      const source = sources.get(module);
      assert.ok(source, module);
      return source;
    });
  const code = await generate();
  assert.match(code, /type RenderingMode = "full" \| "interface-only"/);
  assert.match(code, /temporary\?: boolean \| undefined/);
  assert.match(code, /renderMode\?: RenderingMode \| null \| undefined/);
  sources.set(
    "../automation/game_settings",
    '#[serde(rename_all="kebab-case")] enum RenderingMode { Full, Other(String) }',
  );
  await assert.rejects(generate(), /RenderingMode::Other/);
});

test("the checked-in wire types cover every deserializable Rust domain", async () => {
  const code = readFileSync(
    new URL("../packages/mira/src/wire.generated.ts", import.meta.url),
    "utf8",
  );
  assert.equal(code, await generateWire(), "Run pnpm gen:wire");
  const calls = readFileSync(new URL("../src/scripting/calls.rs", import.meta.url), "utf8");
  const domains = serdeVariants(calls, "ScriptRequest", ['tag="domain"', 'rename_all="camelCase"'])
    .filter((variant) => variant !== "#[serde(skip)]Skua(skua::Request)")
    .map((variant) => variant.split("(")[0]?.replace(/^./, (letter) => letter.toLowerCase()));
  const wire = code.slice(code.indexOf("export type WireArgs"));
  assert.deepEqual(
    Array.from(wire.matchAll(/^  (\w+):/gm), (match) => match[1]),
    domains,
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

function captureRequests() {
  const requests: unknown[] = [];
  connect({
    call(id, request) {
      requests.push(JSON.parse(request));
      queueMicrotask(() => deliver(id, '{"ok":{"ok":true,"status":200}}'));
    },
    cancel: () => assert.fail(),
    ask: () => assert.fail(),
    dismiss: () => assert.fail(),
    status: () => assert.fail(),
  });
  return requests;
}

test("item amounts and equipment options reach the native host under their wire keys", async () => {
  const requests = captureRequests();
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

test("SDK requests preserve nested filters, profiles, patches and untagged HTTP bodies", async () => {
  const requests = captureRequests();
  function* script() {
    const listener = yield* Events.subscribe({
      type: "auraAdded",
      name: "Focus",
      targetId: 42,
      self: true,
      duration: null,
    });
    yield* listener.close();
    yield* Combat.kill("Frogzard", {
      profile: { onCooldown: "skip", steps: [{ skill: 2, pauseAfter: "1 second" }] },
    });
    yield* Quests.register([13, { questId: 14, rewardItemId: 15 }], { temporary: true });
    yield* Settings.update({ customName: null, rendering: "interface-only" }, { temporary: true });
    yield* Flash.call("example", [true, null]);
    yield* Script.beep(2);
    yield* Fs.write("log.txt", "ready");
    yield* Http.request("https://example.com", { method: "POST", json: { done: true } });
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  const tagged = [
    [
      "events",
      "subscribe",
      {
        id: 1,
        filter: {
          type: "auraAdded",
          fields: [
            ["name", "Focus"],
            ["targetId", { number: "42" }],
            ["self", true],
            ["duration", null],
          ],
        },
      },
    ],
    ["feeds", "close", { id: 1 }],
    [
      "combat",
      "kill",
      {
        query: "Frogzard",
        profile: { onCooldown: "skip", steps: [{ skill: 2, pauseAfter: 1000 }] },
      },
    ],
    [
      "questRegistry",
      "register",
      { quests: [{ questId: 13 }, { questId: 14, rewardItemId: 15 }], temporary: true },
    ],
    ["settings", "update", { customName: null, rendering: "interface-only", temporary: true }],
    ["flash", "call", { path: "example", args: [[true, null]] }],
    ["script", "beep", { times: 2 }],
    ["fs", "write", { path: "log.txt", text: "ready" }],
  ] satisfies WireCall[];
  assert.deepEqual(requests, [
    ...tagged.map(([domain, op, args]) => ({ domain, op, ...args })),
    {
      domain: "http",
      url: "https://example.com",
      method: "POST",
      headers: { "content-type": "application/json" },
      body: '{"done":true}',
    } satisfies WireArgs["http"],
  ]);
});
