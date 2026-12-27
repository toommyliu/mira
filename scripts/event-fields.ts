import { RustModule, split, tokens } from "./rust-wire.ts";

export function eventFields(read: (module: string) => string) {
  const events = new RustModule("domain::events", read("../domain/events"));
  const kinds = new Set(events.members("enum", "GameEventKind", ['rename_all="camelCase"']));
  const rows = events.members("enum", "GameEvent", [
    'tag="type"',
    'rename_all="camelCase"',
    'rename_all_fields="camelCase"',
  ]);
  const choices = (module: RustModule, name: string) =>
    module.members("enum", name, ['rename_all="lowercase"']).map((variant) => {
      if (!/^[A-Z]\w*$/.test(variant)) throw new Error(`Unsupported ${name}::${variant}`);
      return variant.toLowerCase();
    });
  const types = new Map<string, string | string[]>([
    ["String", "string"],
    ["bool", "boolean"],
    ["i32", "integer"],
    ["f64", "number"],
    ["domain::world::MonMapId", "integer"],
    [
      "domain::State",
      choices(
        new RustModule(
          "mira_protocol::model::world",
          read("../../crates/protocol/src/model/world"),
        ),
        "State",
      ),
    ],
    [
      "mira_protocol::packet::combat::TargetType",
      choices(
        new RustModule(
          "mira_protocol::packet::combat",
          read("../../crates/protocol/src/packet/combat"),
        ),
        "TargetType",
      ),
    ],
  ]);
  const fields = new Map<string, { entry: string; variants: string[] }>();
  const schema: Record<string, Record<string, string | string[]>> = {};
  for (const row of rows) {
    const [, variant, members] = /^([A-Z]\w*)(?:\{(.+)\})?$/.exec(row) ?? [];
    if (!variant || !kinds.delete(variant)) throw new Error(`Unexpected GameEvent::${row}`);
    const keys: Record<string, string | string[]> = {};
    schema[variant.charAt(0).toLowerCase() + variant.slice(1)] = keys;
    for (const field of members ? split(tokens(members), variant) : []) {
      const [, rename, member, type] =
        /^(?:#\[serde\(rename="(\w+)"\)\])?([a-z_]\w*):(\w+|Option<\w+>)$/.exec(field) ?? [];
      if (!member || !type) throw new Error(`Unsupported field in GameEvent::${variant}: ${field}`);
      const key = rename ?? member.replace(/_(\w)/g, (_, c: string) => c.toUpperCase());
      const inner = type.match(/^Option<(\w+)>$/)?.[1];
      const base = types.get(events.resolve(inner ?? type));
      if (
        !base ||
        (inner && Array.isArray(base)) ||
        Object.hasOwn(keys, key) ||
        key === "type" ||
        key === "__proto__"
      )
        throw new Error(`Unsupported GameEvent field ${variant}.${key}: ${type}`);
      keys[key] = inner ? `${base}?` : base;
      const name = member.replace(/(?:^|_)(\w)/g, (_, c: string) => c.toUpperCase());
      const predicate = (inner ? "Optional" : "") + name;
      const compare = ["username", "name", "map", "cell", "pad"].includes(key)
        ? "same_name"
        : "PartialEq::eq";
      const entry = `"${key}" => ${predicate}(${type}), ${compare}, ${member}`;
      const group = fields.get(predicate);
      if (!group) fields.set(predicate, { entry, variants: [variant] });
      else if (group.entry === entry) group.variants.push(variant);
      else throw new Error(`Conflicting GameEvent predicate ${predicate} in ${variant}`);
    }
  }
  if (kinds.size) throw new Error(`Missing GameEvent variants: ${[...kinds].join(", ")}`);
  const rust = [
    "// AUTO-GENERATED FILE. DO NOT EDIT.",
    "event_fields! {",
    ...[...fields.values()].map(
      ({ entry, variants }) => `    ${entry} in [${variants.join(", ")}];`,
    ),
    "}",
    "",
  ].join("\n");
  return { rust, schema };
}
