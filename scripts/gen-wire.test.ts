import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { start } from "../packages/mira/src/bootstrap.ts";
import * as Fs from "../packages/mira/src/fs.ts";
import * as Http from "../packages/mira/src/http.ts";
import {
  Bank,
  Combat,
  Drops,
  Events,
  Flash,
  House,
  Inventory,
  Packets,
  Player,
  Quests,
  Script,
  Settings,
  Shops,
  TempInventory,
} from "../packages/mira/src/mira.ts";
import { connect, takePending } from "../packages/mira/src/native.ts";
import type { WireArgs } from "../packages/mira/src/wire.generated.ts";
import { eventFields } from "./event-fields.ts";
import { generateWire, requestTuples } from "./gen-wire.ts";
import { RustModule } from "./rust-wire.ts";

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
    use crate::domain::inventory::ItemQuery;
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
  assert.deepEqual(requestTuples(source), [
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
  assert.deepEqual(requestTuples(source), ['[op: "set", args: { type: string }]']);
  assert.throws(() => requestTuples(nested), /Request/);
  assert.throws(() => requestTuples(request("One") + request("Two")), /Request/);
});

test("renamed fields, defaults, nested options and collections preserve their JSON shapes", () => {
  const source =
    `use std::collections::HashMap; use crate::automation::config::{rounded, present};` +
    request(`
    Store {
      #[serde(rename = "type")] kind: String,
      #[serde(default)] temporary: bool,
      #[serde(default, deserialize_with = "present")] name: Option<Option<String>>,
      #[serde(default, deserialize_with = "present")] target: Option<String>,
      #[serde(default, deserialize_with = "rounded")] delay_ms: Option<u32>,
      rows: Vec<HashMap<String, Option<serde_json::Value>>>,
      pairs: Option<Vec<(String, bool)>>,
    }
  `);
  assert.deepEqual(requestTuples(source), [
    '[op: "store", args: { type: string; temporary?: boolean | undefined; name?: string | null | undefined; target?: string | undefined; delayMs?: number | null | undefined; rows: ReadonlyArray<Readonly<Record<string, Json | null>>>; pairs?: ReadonlyArray<readonly [string, boolean]> | null | undefined }]',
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
  const source = "use crate::domain::world::MonsterQuery;" + request("Farm(Box<Farm>)") + farm;
  assert.deepEqual(requestTuples(source), [
    '[op: "farm", args: { monster: MonsterQuery; skillIntervalMs?: number | null | undefined }]',
  ]);
  assert.throws(() => requestTuples(source.replace("Option<u64>", "Other")), /Farm/);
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
    request("Items, Get { #[serde(flatten)] extra: String }"),
    request('Items, Get { #[serde(rename = "key")] name: String, key: bool }'),
    request("Items, Get { op: String }"),
    request("Items, Get { domain: String }"),
    request("Items, Get { query: OtherQuery }"),
  ]) {
    assert.throws(() => requestTuples(source), /Request/);
  }
});

test("maps require string keys and supported value types even inside lists", () => {
  const source = (type: string) =>
    "use std::collections::HashMap;" + request(`Get { values: ${type} }`);
  assert.throws(() => requestTuples(source("Vec<HashMap<String, Other>>")), /Unresolved Other/);
  assert.throws(
    () => requestTuples(source("HashMap<i32, String>")),
    /Unsupported container HashMap/,
  );
});

const scriptRequest = (body: string) => `
  use super::{new_domain, environment, skua};
  #[serde(tag = "domain", rename_all = "camelCase")]
  enum ScriptRequest { ${body} }
  #[derive(serde::Serialize)]
  #[serde(untagged)]
  enum Settled<T> { Success { ok: T }, Failure { error: String } }
`;

const dialog =
  request("Confirm") +
  `
  fn answer(request: Request) -> Json {
    match request { Request::Confirm => reply!(bool, true) }
  }
`;

test("ScriptRequest discovers new domains and rejects unknown variants and serde rules", async () => {
  const generate = (calls: string) =>
    generateWire((module) => {
      if (module === "calls") return scriptRequest(calls);
      if (module === "dialog") return dialog;
      return (
        request("Ping") +
        `
        fn serve(request: Request) -> CallResult {
          Ok(match request { Request::Ping => reply!(bool, true) })
        }`
      );
    });
  const code = await generate("NewDomain(new_domain::Request), #[serde(skip)] Skua(skua::Request)");
  assert.match(code, /newDomain: \[op: "ping"\]/);
  assert.match(code, /newDomain: \{ ping: boolean \}/);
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
    ["dialog", dialog],
    [
      "environment",
      `
      use super::automation::Change;
      use crate::automation::config::DropPatch;
      ${request("Configure(Change<P>)").replace("enum Request", "enum ItemRequest<P>")}
      pub(crate) type DropRequest = ItemRequest<DropPatch>;
      fn serve_drops(request: DropRequest) -> CallResult {
        Ok(match request { DropRequest::Configure(_) => reply!((), ()) })
      }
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
      use super::game_settings::RenderingMode;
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

test("the checked-in wire types are current", async () => {
  const code = readFileSync(
    new URL("../packages/mira/src/wire.generated.ts", import.meta.url),
    "utf8",
  );
  assert.equal(code, await generateWire(), "Run pnpm gen:wire");
});

function mutate(file: string, from: string, to: string) {
  return generateWire((module) => {
    const source = readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");
    if (module !== file) return source;
    assert.ok(source.includes(from), `Missing ${from} in ${file}`);
    return source.replace(from, to);
  });
}

test("event filters follow the Rust event fields, nullability and choice values", async () => {
  const rust = (module: string) =>
    readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");
  assert.equal(rust("events/fields"), eventFields(rust).rust, "Run pnpm gen:wire");
  const renamed = await mutate(
    "../domain/events",
    "zone: String,",
    '#[serde(rename = "area")] zone: String,',
  );
  assert.match(renamed, /zone: \{ area: "string" \}/);
  await assert.rejects(
    mutate("../domain/events", 'rename = "self"', 'rename = "local"'),
    /Conflicting.*IsSelf/,
  );
  const required = await mutate("../domain/events", "icon: Option<String>", "icon: String");
  assert.match(required, /duration: "number\?",\s+icon: "string"/);
  const added = await mutate(
    "../../crates/protocol/src/model/world",
    "Dead,\n    Idle,",
    "Dead, Away, Idle,",
  );
  assert.match(added, /state: \["dead", "away", "idle", "combat"\]/);
  await assert.rejects(
    mutate("../domain/events", "icon: Option<String>", "icon: Vec<String>"),
    /icon/,
  );
});

test("Rust visibility never becomes part of a serialized key", () => {
  for (const visibility of ["pub", "pub(crate)", "pub(super)", ""]) {
    const source =
      request("Send(Box<Payload>)") +
      `
      #[serde(rename_all = "camelCase", deny_unknown_fields)]
      pub struct Payload { ${visibility} timeout_ms: u64, published: bool }
    `;
    assert.deepEqual(requestTuples(source), [
      '[op: "send", args: { timeoutMs: number; published: boolean }]',
    ]);
  }
  for (const visibility of ["pub(self)", "pub(in crate::scripting)"]) {
    assert.throws(
      () => requestTuples(request(`Send { ${visibility} timeout_ms: u64 }`)),
      /Unsupported field/,
    );
  }
});

test("field types resolve in their declaring module even inside containers", async () => {
  for (const name of ["Slot", "WatchdogAction"]) {
    const source = `enum ${name} { Other } ${request(`Set { value: Option<Vec<${name}>> }`)}`;
    assert.throws(() => requestTuples(source), new RegExp(`Unsupported type .*::${name}`));
  }
  const aliased =
    "use crate::domain::enhancements::Slot as Position;" + request("Set { slot: Position }");
  assert.deepEqual(requestTuples(aliased), ['[op: "set", args: { slot: Slot }]']);
  await assert.rejects(
    mutate("inventory", "enhancements::Slot", "other::Slot"),
    /domain::other::Slot/,
  );
  await assert.rejects(
    mutate("automation", "watchdog::{Rule, WatchdogAction}", "watchdog::Rule"),
    /Unresolved WatchdogAction/,
  );
  await assert.rejects(
    mutate("script", "std::num::NonZeroU32", "crate::ids::NonZeroU32"),
    /ids::NonZeroU32/,
  );
  await assert.rejects(
    mutate(
      "environment",
      "automation::{Change, EditScope}",
      "other::Change, automation::EditScope",
    ),
    /Unsupported Change/,
  );
});

test("chained imports resolve through their roots in either order", () => {
  assert.throws(() => new RustModule("test", "use a::b; use b::a;"), /Cyclic import/);
  const selfImport = new RustModule("test", "use serde_json::{self, Value};");
  assert.equal(selfImport.resolve("Value"), "serde_json::Value");
  assert.equal(selfImport.resolve("serde_json::Map"), "serde_json::Map");
  const alias = "use self::other as domain;";
  const slot = "use domain::enhancements::Slot;";
  for (const uses of [alias + slot, slot + alias]) {
    const source = "mod other {} " + uses + request("Set { slot: Slot }");
    assert.throws(() => requestTuples(source), /other::enhancements::Slot/);
  }
  const source =
    "use gear::Slot; use crate::domain::enhancements as gear;" + request("Set { slot: Slot }");
  assert.deepEqual(requestTuples(source), ['[op: "set", args: { slot: Slot }]']);
  assert.throws(
    () => requestTuples(request('Send { #[serde(rename = "toJSON")] hook: String }')),
    /Reserved field/,
  );
  assert.throws(
    () =>
      new RustModule("test", "#[cfg(any())] impl TryFrom<u8> for Skill {}").implementation(
        "TryFrom<u8> for Skill",
      ),
    /Unsupported attributes/,
  );
  assert.throws(
    () =>
      new RustModule(
        "test",
        "impl TryFrom<u8> for Skill {} impl TryFrom<u8> for Skill {}",
      ).implementation("TryFrom<u8> for Skill"),
    /Duplicate impl/,
  );
});

test("nested Rust field changes alter the generated contract", async () => {
  const slots = await mutate(
    "../../crates/protocol/src/model/combat",
    "ITEM_SLOT: usize = 5",
    "ITEM_SLOT: usize = 6",
  );
  assert.match(slots, /type Skill = 0 \| 1 \| 2 \| 3 \| 4 \| 5 \| 6;/);
  const faction = await mutate("../domain/player", 'rename = "factionId"', 'rename = "groupId"');
  assert.match(faction, /type FactionQuery = string \| \{ groupId: number \}/);
  const conditions = await mutate("../domain/profiles", "of: Who,", "of: Who, new_flag: bool,");
  assert.match(conditions, /type: "hp"; of: Who; newFlag: boolean/);
  assert.match(conditions, /hp: \{ type: "scalar", of: "scalar", newFlag: "scalar"/);
  assert.doesNotMatch(conditions, /mp: \{[^}]*newFlag/);
  const fields = await mutate("events", "Flag(bool)", "Flag(u32)");
  assert.match(fields, /type Field = string \| number \| \{ number: string \} \| null/);
  const trigger = await mutate(
    "loop_taunt",
    "Message { includes: String }",
    "Message { includes: String, urgent: bool }",
  );
  assert.match(
    trigger,
    /on: \{ type: "focus" \} \| \{ type: "message"; includes: string; urgent: boolean \}/,
  );
  assert.match(trigger, /type Trigger = \{ includes: string; skill: Skill \}/);
});

test("only tagged variants can give one key different shapes", async () => {
  const lists = await mutate("../domain/profiles", "of: Who,", "of: Who, name: Vec<Text>,");
  assert.match(lists, /hp: \{ type: "scalar", of: "scalar", name: \["scalar"\]/);
  await assert.rejects(
    mutate(
      "../domain/shops",
      "shop_item_id: i32,",
      'shop_item_id: i32, #[serde(rename = "itemId")] item_id: Vec<i32>,',
    ),
    /Conflicting field ShopItemQuery\.itemId/,
  );
});

test("newtype and custom serde mappings reject incompatible Rust declarations", async () => {
  for (const [module, before, after, error] of [
    ["feeds", "FeedId(pub(super) u64)", "FeedId(pub(super) String)", /FeedId/],
    ["../army/loop_taunt", "struct Lease(u64)", "struct Lease(u32)", /Lease/],
    ["../army/mod", "use loop_taunt::", "use other::", /Lease re-export/],
    ["../../crates/protocol/src/model/combat", "<= Self::ITEM_SLOT", "< Self::ITEM_SLOT", /Skill/],
    ["../../crates/protocol/src/model/combat", 'try_from = "u8"', 'try_from = "String"', /Skill/],
    ["../domain/profiles", "struct Text(String)", "struct Text(u32)", /Text/],
    ["../domain/quests", 'from = "i32"', 'from = "String"', /TurnIns/],
    [
      "automation",
      "pub(super) patch: P,",
      "pub(super) patch: P, #[serde(flatten)] extra: P,",
      /Change flatten/,
    ],
  ] as const) {
    await assert.rejects(mutate(module, before, after), error);
  }
});

test("reply types follow the value Rust serializes and required nullable record fields", async () => {
  const hp = await mutate("player", "Hp => reply!(i32,", "Hp => reply!(Option<i32>,");
  assert.match(hp, /hp: number \| null;/);
  const item = await mutate(
    "../../crates/protocol/src/model/inventory",
    "class_rank: Option<i32>,",
    "class_rank: Option<i32>, required_level: Option<i32>,",
  );
  assert.match(item, /readonly requiredLevel: number \| null;/);
  const prompt = await mutate(
    "dialog",
    "reply!(Option<&str>, entered)",
    "reply!(&str, entered.unwrap())",
  );
  assert.match(prompt, /prompt: string;/);
  const reason = await mutate(
    "../../crates/protocol/src/model/auth",
    "    ChatRestricted,",
    "    ChatRestricted, ServerBusy,",
  );
  assert.match(reason, /"serverBusy"/);
});

test("handlers cannot silently drop, bypass or erase a reply contract", async () => {
  const arm = "Request::Hp => reply!(i32, player::get_hp(loader)?),";
  for (const [before, after, error] of [
    [arm, "", /Missing reply.*hp/],
    [arm, arm + arm, /Unexpected reply.*Hp/],
    [arm, "Request::Hp => json!(player::get_hp(loader)?),", /typed reply!/],
    [arm, "Request::Hp => reply!(serde_json::Value, json!(0)),", /Unsupported reply type/],
    ["Ok(match request {", "if ready { return Ok(json!(0)); } Ok(match request {", /Early return/],
    ["fn serve(", "fn dispatch(", /Expected one reply handler/],
  ] as const)
    await assert.rejects(mutate("player", before, after), error);
});

test("unsupported reply serialization and duplicate flattened fields fail generation", async () => {
  for (const [file, before, after, error] of [
    [
      "../../crates/protocol/src/model/inventory",
      "class_rank: Option<i32>,",
      'class_rank: Option<i32>, #[serde(skip_serializing_if="Option::is_none")] other: Option<i32>,',
      /Unsupported reply serde/,
    ],
    ["../domain/roster", 'rename = "self"', 'rename = "username"', /Duplicate reply field/],
    ["../../crates/protocol/src/model/world", "x: f64,", "x: Unknown,", /Unresolved Unknown/],
    [
      "../../crates/protocol/src/model/world",
      "pub mon_map_id: MonMapId,",
      '#[serde(serialize_with = "MonMapId::as_text")] pub mon_map_id: MonMapId,',
      /Unsupported reply serde rule/,
    ],
    ["reply", "serializer.serialize_bool(OK)", "serializer.serialize_bool(!OK)", /success flag/],
  ] as const)
    await assert.rejects(mutate(file, before, after), error);
});

function captureRequests(reply = '{"ok":{"ok":true,"status":200}}') {
  const requests: unknown[] = [];
  connect({
    beginExit: () => assert.fail(),
    beginLogout: () => assert.fail(),
    call(id, request, text) {
      const fields = JSON.parse(request);
      if (text !== undefined) fields.text = text;
      requests.push(fields);
      queueMicrotask(() => takePending(id)?.(JSON.parse(reply)));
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
    const filter = {
      type: "auraAdded" as const,
      name: "Focus",
      targetId: 42,
      self: true,
      duration: 3.9999999999999996,
      icon: null,
      get monMapId(): never {
        throw new Error("monMapId belongs to another event");
      },
    };
    const open = Events.subscribe(filter);
    filter.duration = 4;
    const listener = yield* open;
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
            ["duration", { number: "3.9999999999999996" }],
            ["icon", null],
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

test("requests carry only the fields of the chosen variant", async () => {
  const requests = captureRequests();
  function* script() {
    const when = [
      { type: "mp", atLeast: 10, of: "me", measure: NaN },
      { type: "hp", of: "me", atMost: 5, name: "Focus" },
    ] as const;
    yield* Combat.kill("*", { profile: { onCooldown: "wait", steps: [{ skill: 1, when }] } });
    const open = { kind: "public", room: NaN } as const;
    yield* Script.options.update({ rooms: open });
    for (const shopItemId of [21, 1.5]) {
      const listing = { shopItemId, itemId: 11482 };
      yield* Shops.buy(listing);
    }
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  const when = [
    { type: "mp", atLeast: 10 },
    { type: "hp", of: "me", atMost: 5 },
  ];
  assert.deepEqual(requests, [
    {
      domain: "combat",
      op: "kill",
      query: "*",
      profile: { onCooldown: "wait", steps: [{ skill: 1, when }] },
    },
    { domain: "scriptOptions", op: "update", rooms: { kind: "public" } },
    { domain: "shops", op: "buy", query: { shopItemId: 21 } },
    { domain: "shops", op: "buy", query: { shopItemId: 1.5 } },
  ]);
});

test("requests read their arguments when the call is made", async () => {
  const requests = captureRequests();
  function* script() {
    const item = { itemId: 7, quantity: 2 };
    const sale = Shops.sell(item, item);
    const farmed = Combat.farm("*", item);
    const quests = [13, 14];
    const accepted = Quests.acceptBatch(quests);
    const patch = { hidePlayers: true };
    const updated = Settings.update(patch, { temporary: true });
    Object.assign(item, { itemId: 8, quantity: 9 });
    quests.push(15);
    patch.hidePlayers = false;
    yield* sale;
    yield* farmed;
    yield* accepted;
    yield* updated;
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [
    { domain: "shops", op: "sell", query: { itemId: 7 }, quantity: 2 },
    { domain: "combat", op: "farm", monster: "*", item: { itemId: 7 }, quantity: 2 },
    { domain: "quests", op: "acceptBatch", questIds: [13, 14] },
    { domain: "settings", op: "update", hidePlayers: true, temporary: true },
  ]);
});

test("steps read only the fields a request has, including inherited ones", async () => {
  const requests = captureRequests();
  class Shared {
    get onCooldown() {
      return "skip" as const;
    }
    get unrelated(): never {
      throw new Error("read a field no request has");
    }
  }
  function* script() {
    const step = Object.assign(new Shared(), {
      skill: 1 as const,
      pauseAfter: "1 second" as const,
    });
    yield* Combat.kill("*", { profile: { onCooldown: "wait", steps: [step] } });
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [
    {
      domain: "combat",
      op: "kill",
      query: "*",
      profile: { onCooldown: "wait", steps: [{ skill: 1, pauseAfter: 1000, onCooldown: "skip" }] },
    },
  ]);
});

test("patches read only the fields a request has, including inherited ones", async () => {
  const requests = captureRequests();
  class Patch {
    readonly #enabled = true;
    get enabled() {
      return this.#enabled;
    }
    get hidePlayers() {
      return this.#enabled;
    }
    get unrelated(): never {
      throw new Error("read a field no request has");
    }
  }
  function* script() {
    const patch = Object.assign(new Patch(), { walkSpeed: 8, temporary: true });
    yield* Settings.update(patch);
    yield* Drops.configure(patch, { temporary: true });
    yield* Quests.configure(patch);
    yield* Player.boosts.configure(patch);
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [
    { domain: "settings", op: "update", hidePlayers: true, walkSpeed: 8 },
    { domain: "dropRegistry", op: "configure", enabled: true, temporary: true },
    { domain: "questRegistry", op: "configure", enabled: true },
    { domain: "boostRegistry", op: "configure", enabled: true },
  ]);
});

test("null step conditions and triggers count as omitted", async () => {
  const requests = captureRequests();
  function* script() {
    const profile = JSON.parse(
      '{"onCooldown":"wait","triggers":null,"steps":[{"skill":1,"when":null}]}',
    );
    yield* Combat.kill("*", { profile });
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [
    {
      domain: "combat",
      op: "kill",
      query: "*",
      profile: { onCooldown: "wait", steps: [{ skill: 1 }] },
    },
  ]);
});

test("extra patch keys cannot replace the requested domain or operation", async () => {
  const requests = captureRequests();
  function* script() {
    const patch = { domain: "boostRegistry", op: "configure", hidePlayers: true };
    yield* Settings.update(patch);
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [{ domain: "settings", op: "update", hidePlayers: true }]);
});

test("a patch cannot replace the request through toJSON", async () => {
  const requests = captureRequests();
  function* script() {
    const patch = {
      hidePlayers: true,
      toJSON: () => ({ domain: "boostRegistry", op: "configure" }),
    };
    yield* Settings.update(patch);
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, [{ domain: "settings", op: "update", hidePlayers: true }]);
});

test("packets snapshot each value once and omit undefined object properties", async () => {
  const requests = captureRequests();
  let reads = 0;
  let hooks = 0;
  const row = {
    get n() {
      return ++reads === 1 ? 42 : NaN;
    },
    get toJSON() {
      hooks++;
      return undefined;
    },
    ["__proto__"]: true,
  };
  function* script() {
    const packet = Packets.sendToClient({ cmd: "x", target: undefined, payload: [row, row] });
    assert.equal(reads, 0);
    yield* packet;
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.equal(reads, 1);
  assert.equal(hooks, 1);
  const saved = { n: 42, ["__proto__"]: true };
  assert.deepEqual(requests, [
    {
      domain: "packets",
      op: "sendToClient",
      data: { cmd: "x", payload: [saved, saved] },
    },
  ]);
});

test("packet errors identify the invalid field and keep the script call site", async () => {
  const requests = captureRequests();
  const cycle: unknown[] = [];
  cycle.push(cycle);
  const hook = () => assert.fail("toJSON must never run");
  const cases: [unknown, RegExp][] = [
    [cycle, /data\.payload\[0\].*cycl/i],
    [[Symbol()], /data\.payload\[0\].*symbol/],
    [{ n: Infinity }, /data\.payload\.n.*Infinity/],
    [{ n: NaN }, /data\.payload\.n.*NaN/],
    [
      {
        get n() {
          throw new Error("could not read n");
        },
      },
      /data\.payload\.n.*could not read n/,
    ],
    [new Map(), /data\.payload.*plain object/],
    [new Set(), /data\.payload.*plain object/],
    [new Date(), /data\.payload\.toJSON.*function/],
    [1n, /data\.payload.*bigint/],
    [() => 1, /data\.payload.*function/],
    [[undefined], /data\.payload\[0\].*undefined/],
    [Array(1), /data\.payload\[0\].*sparse/],
    [Object.defineProperty({}, "toJSON", { value: hook }), /data\.payload\.toJSON.*function/],
    [Object.assign([], { toJSON: hook }), /data\.payload\.toJSON.*function/],
    [Object.create({ toJSON: hook }), /data\.payload\.toJSON.*function/],
  ];
  const rawJson = (JSON as { rawJSON?: (text: string) => unknown }).rawJSON;
  if (typeof rawJson === "function") cases.push([rawJson("42"), /data\.payload.*raw JSON/]);
  function createInvalidPacket(payload: unknown) {
    return Packets.sendToClient({ cmd: "test", payload });
  }
  function* script() {
    for (const [payload, reason] of cases) {
      const packet = createInvalidPacket(payload);
      try {
        yield* packet;
        assert.fail("Expected invalid packet to fail");
      } catch (error) {
        assert.ok(error instanceof Error);
        assert.match(error.message, reason);
        assert.match(error.stack ?? "", /createInvalidPacket/);
      }
    }
  }
  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  assert.deepEqual(requests, []);
});

test("native packet failures keep the script call site", async () => {
  const requests = captureRequests('{"error":"client offline"}');
  function createValidPacket() {
    return Packets.sendToClient({ cmd: "test" });
  }
  const packet = createValidPacket();
  const result = await new Promise<unknown[]>((resolve) =>
    start(packet, (...args: unknown[]) => resolve(args)),
  );
  assert.equal(requests.length, 1);
  assert.equal(result[0], "failed");
  assert.ok(result[1] instanceof Error);
  assert.equal(result[1].message, "client offline");
  assert.match(result[1].stack ?? "", /createValidPacket/);
});
