import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";

import { equipmentSlots, gamePaths } from "./game-constants.ts";
import { parseBridge, readSources, type Bridge } from "./gen-bridge.ts";
import {
  RustRequests,
  rename,
  rust,
  rustFields,
  structRules,
  type RustField,
} from "./rust-requests.ts";
import { split, tokens, type RustModule } from "./rust-wire.ts";

const pascal = (name: string) => name[0]!.toUpperCase() + name.slice(1);

// Skua owns its entire private domain and uses this subset of the shared scripting API.
const native = new Map([
  ["auth", ["loggedIn", "login", "logout", "connect"]],
  ["autoRelogin", ["get", "update"]],
  ["settings", ["get", "update"]],
  ...["questRegistry", "dropRegistry", "boostRegistry"].map((domain): [string, string[]] => [
    domain,
    ["register", "unregister", "registered", "config", "configure"],
  ]),
  ["player", ["state", "waitForCombatExit", "member", "hasBoost", "joinMap", "walkTo", "rest"]],
  ["world", ["setSpawnPoint", "mapItem"]],
  [
    "combat",
    [
      "attack",
      "useSkill",
      "canUseSkill",
      "skillCooldown",
      "cancelTarget",
      "cancelAutoAttack",
      "exit",
      "hunt",
    ],
  ],
  ["inventory", ["equip", "use"]],
  ["bank", ["load", "open", "deposit", "withdraw", "swap"]],
  ["quests", ["loadBatch", "accept", "inProgress", "available", "canComplete", "complete"]],
  ["drops", ["items", "item", "contains", "accept", "reject"]],
  ["shops", ["load", "loadHairShop", "isOpen", "buy", "sell"]],
  ["packets", ["sendToServer"]],
  ["feeds", ["next"]],
]);

const scalars = new Map([
  ["String", "string"],
  ["bool", "bool"],
  ["i32", "int"],
  ["u8", "int"],
  ["u32", "uint"],
  ["u64", "long"],
  ["usize", "long"],
  ["f64", "double"],
  ["serde_json::Value", "JsonNode?"],
]);

type Value = { type: string; value: string };
type Parameter = Value & { key: string; optional: boolean };

function argumentsOf(params: Parameter[]) {
  return params
    .map(({ key, type, optional }) => (optional ? `${type}? ${key} = null` : `${type} ${key}`))
    .join(", ");
}

function properties(params: Parameter[]) {
  return params.map(({ key, value }) => (key === value ? key : `${key} = ${value}`));
}

class CSharp extends RustRequests {
  readonly definitions = new Map<string, string>();

  fields(fields: RustField[]): Parameter[] {
    return fields
      .map(({ module, key, type, optional }) => ({
        key,
        optional,
        ...this.resolve(module, type, key, optional),
      }))
      .sort((a, b) => Number(a.optional) - Number(b.optional));
  }

  resolve(module: RustModule, type: string, key: string, optional = false): Value {
    const option = type.match(/^Option<(.+)>$/);
    if (option?.[1]) return this.resolve(module, option[1], key, true);
    const list = type.match(/^Vec<(.+)>$/);
    if (list?.[1]) {
      const item = this.resolve(module, list[1], "item");
      return {
        type: `IEnumerable<${item.type}>`,
        value:
          item.value === "item"
            ? key
            : `${key}${optional ? "?" : ""}.Select(item => ${item.value})`,
      };
    }
    const path = module.resolve(type);
    const scalar = scalars.get(this.primitive(path) ?? path);
    if (scalar) return { type: scalar, value: key };
    const name =
      path === "scripting::skua::wait::Condition"
        ? "WaitCondition"
        : path.slice(path.lastIndexOf("::") + 2);
    if (!this.definitions.has(path)) this.definitions.set(path, this.definition(path, name));
    return {
      type: name,
      value: name === "Registered" ? key : `${key}${optional ? "?" : ""}.Value`,
    };
  }

  private definition(path: string, name: string): string {
    const module = this.module(path.slice(0, path.lastIndexOf("::")));
    let constructors: string[];
    switch (path) {
      case "automation::quests::Registered": {
        const fields = rustFields(module, module.members("struct", name, structRules), name);
        const parameters = this.fields(fields).map((field) => ({
          ...field,
          key: pascal(field.key),
        }));
        return `internal sealed record ${name}(${argumentsOf(parameters)});`;
      }
      case "scripting::skua::wait::Condition":
        constructors = this.variants(module, "Condition", "kind").map(({ operation, fields }) =>
          this.construct(name, pascal(operation), fields, `kind = "${operation}"`),
        );
        break;
      default: {
        const values = this.enumValues(path);
        if (values) {
          constructors = values.map(
            ({ member, value }) => `internal static readonly ${name} ${member} = new("${value}");`,
          );
          break;
        }
        const tagged = path === "domain::rooms::Rooms";
        const camel = path === "domain::world::MonsterQuery";
        const rules = tagged
          ? ['tag="kind"', 'rename_all="kebab-case"']
          : camel
            ? ["untagged", 'rename_all_fields="camelCase"']
            : ["untagged"];
        constructors = module.members("enum", name, rules).map((member) => {
          const match = member.match(/^([A-Z]\w*)(?:\((\w+)\)|\{(.+)\})?$/);
          if (!match?.[1] || (tagged && match[2]))
            throw new Error(`Unsupported ${path}::${member}`);
          if (match[2]) {
            const { type, value } = this.resolve(module, match[2], "value");
            return `internal static ${name} ${match[1]}(${type} value) => new(${value});`;
          }
          const fields = match[3]
            ? rustFields(module, split(tokens(match[3]), path), path, camel)
            : [];
          return this.construct(
            name,
            match[1],
            fields,
            tagged ? `kind = "${rename(match[1], "kebab-case")}"` : undefined,
          );
        });
        break;
      }
    }
    return `internal sealed class ${name}
{
    internal object Value { get; }
    private ${name}(object value) => Value = value;

    ${constructors.join("\n    ")}
}`;
  }

  construct(type: string, method: string, fields: RustField[], tag?: string): string {
    const params = this.fields(fields);
    const values = properties(params);
    if (tag) values.unshift(tag);
    if (!values.length) throw new Error(`Unsupported ${type}::${method}`);
    const visibility = method === "SkuaCall" ? "private" : "internal";
    const signature = `${visibility} static ${type} ${method}(${argumentsOf(params)})`;
    const body = `new(new { ${values.join(", ")} });`;
    return signature.length + body.length > 110
      ? `${signature} =>\n        ${body}`
      : `${signature} => ${body}`;
  }

  patch(method: string, fields: RustField[], tag: string) {
    const entries = this.fields(fields).map(({ key, type, value, optional }) => {
      if (!optional) throw new Error(`Required patch field ${method}.${key}`);
      const nullable = type === "string" ? "?" : "";
      const rhs = value === key ? "value" : "Json.Node(value.Value)";
      return `internal ${type}${nullable} ${pascal(key)} { init => Fields["${key}"] = ${rhs}; }`;
    });
    return `internal sealed class ${method}() : Patch(${tag})
        {
            ${entries.join("\n            ")}
        }`;
  }

  methods() {
    const methods: string[] = [];
    const patches: string[] = [];
    const wanted = new Set(
      [...native].flatMap(([domain, ops]) => ops.map((op) => `${domain}.${op}`)),
    );
    for (const { domain, origin, name, skua } of this.domains()) {
      if (!skua && !native.has(domain)) continue;
      for (const { operation, fields } of this.variants(this.module(origin), name)) {
        if (!skua && !wanted.delete(`${domain}.${operation}`)) continue;
        const method = pascal(domain) + pascal(operation);
        if (["AutoReloginUpdate", "SettingsUpdate", "DropRegistryConfigure"].includes(method)) {
          patches.push(this.patch(method, fields, `"${domain}", "${operation}"`));
        } else {
          methods.push(
            this.construct("Request", method, fields, `domain = "${domain}", op = "${operation}"`),
          );
        }
      }
    }
    if (wanted.size) throw new Error(`Missing Rust operations: ${[...wanted].join(", ")}`);
    methods.push(`internal partial class Patch
    {
        ${patches.join("\n\n        ")}
    }`);
    return methods;
  }
}

const flashTypes = new Map([
  ["int", "int"],
  ["String", "string"],
  ["Boolean", "bool"],
  ["Array", "string?[]"],
  ["Object", "JsonNode?"],
]);

function callbacks(source: string, bridge: Bridge) {
  const list = tokens(source)
    .join("")
    .match(/constCALLBACKS:&\[&str\]=&\[([^\]]+)\];/)?.[1];
  if (!list) throw new Error("Missing Skua CALLBACKS allowlist");
  const functions = new Map(bridge.exports.map((entry) => [entry.name, entry]));
  const methods: string[] = [];
  const flash: string[] = [];
  let previous = "";
  for (const literal of split(tokens(list), "CALLBACKS")) {
    const match = literal.match(/^"(skua|flash)\.(\w+)"$/);
    const entry = functions.get(literal.slice(1, -1));
    if (!entry || !match?.[2]) throw new Error(`Unknown Skua callback ${literal}`);
    if (entry.name <= previous) throw new Error("Skua CALLBACKS must be sorted and unique");
    previous = entry.name;
    flash.push(`"${match[2]}" => ${literal},`);
    // IFlashUtil supplies the path-based Flash methods as default interface implementations.
    if (match[1] === "flash" && entry.name !== "flash.sendClientPacket") continue;
    const args: string[] = [];
    const parameters = entry.parameters.map((param) => {
      if (param.kind === "rest") throw new Error(`Unsupported arguments for ${entry.name}`);
      const type = flashTypes.get(param.type);
      if (!type) throw new Error(`Unsupported type ${param.type} for ${entry.name}`);
      args.push(param.type === "Array" ? `Json.Node(${param.name})` : param.name);
      if (param.kind === "required") return `${type} ${param.name}`;
      return param.fallback.kind === "null"
        ? `${type}? ${param.name} = null`
        : `${type} ${param.name} = ${JSON.stringify(param.fallback.value)}`;
    });
    methods.push(
      `internal static Request Callback${pascal(match[2])}(${parameters.join(", ")}) =>\n        SkuaCall(${literal}, [${args.join(", ")}]);`,
    );
  }
  return `internal static Request FromFlash(string function, object[] args) =>
        SkuaCall(function switch
        {
            ${flash.join("\n            ")}
            _ => throw new Protocol.MiraException($"Mira doesn't expose skua.{function} to Skua scripts"),
        }, args.Select(Json.Node));

    ${methods.join("\n\n    ")}`;
}

function constants(name: string, rows: readonly (readonly [string, string])[]) {
  const fields = rows.map(([field, value]) => {
    const key = field.toLowerCase().split("_").map(pascal).join("");
    return `    internal const string ${key} = ${value};`;
  });
  return `internal static class ${name}
{
${fields.join("\n")}
}`;
}

export async function generateSkua(read = rust, bridge?: Bridge): Promise<string> {
  const types = new CSharp(read);
  const methods = types.methods();
  return `// <auto-generated by pnpm gen:skua />
#nullable enable

using System.Text.Json.Nodes;

namespace Mira.Skua.Bot;

${constants("GamePath", gamePaths())}

${[...types.definitions.values()].join("\n\n")}

internal partial class Request
{
    ${methods.join("\n\n    ")}

    ${callbacks(read("skua/mod"), bridge ?? parseBridge(await readSources()))}
}
`;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { check: { type: "boolean" } } });
  const slots = `// <auto-generated by pnpm gen:skua />
namespace Skua.Core.Models.Items;

${constants("EquipmentSlot", equipmentSlots())}
`;
  for (const [file, code] of [
    ["Bot/Requests.g.cs", await generateSkua()],
    ["Models/Game/EquipmentSlot.g.cs", slots],
  ] as const) {
    const output = new URL(`../skua/${file}`, import.meta.url);
    if (existsSync(output) && readFileSync(output, "utf8") === code) continue;
    if (values.check) {
      console.error(`${file} is out of date. Run pnpm gen:skua`);
      process.exitCode = 1;
    } else {
      writeFileSync(output, code);
    }
  }
}
