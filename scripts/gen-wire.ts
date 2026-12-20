import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";

import { format } from "oxfmt";

const output = new URL("../packages/mira/src/wire.generated.ts", import.meta.url);
const rust = (module: string) =>
  readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");

function tokens(source: string): string[] {
  const result: string[] = [];
  const lex =
    /\/\/[^\n]*|\/\*|[bc]?r(#*)"|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:x\w\w|u\{[\da-f_]+\}|.)|[^'\\\n])'|(?:r#)?\w+|::|\S/gu;
  for (let match; (match = lex.exec(source));) {
    const token = match[0];
    if (token.startsWith("//")) continue;
    if (token === "/*") {
      const comment = /\/\*|\*\//g;
      comment.lastIndex = lex.lastIndex;
      let depth = 1;
      while (depth) {
        const delimiter = comment.exec(source);
        if (!delimiter) throw new Error("Unterminated Rust comment");
        depth += delimiter[0] === "/*" ? 1 : -1;
      }
      lex.lastIndex = comment.lastIndex;
    } else if (match[1] !== undefined) {
      const end = '"' + match[1];
      const index = source.indexOf(end, lex.lastIndex);
      if (index === -1) throw new Error("Unterminated Rust string");
      result.push('"' + source.slice(lex.lastIndex, index) + '"');
      lex.lastIndex = index + end.length;
    } else {
      result.push(token.replace(/^r#/, ""));
    }
  }
  return result;
}

function split(input: string[], context: string): string[] {
  const members: string[] = [];
  const stack: string[] = [];
  const closing = new Map([
    ["(", ")"],
    ["{", "}"],
    ["[", "]"],
    ["<", ">"],
  ]);
  let from = 0;
  for (const [i, token] of input.entries()) {
    const end = closing.get(token);
    if (end) stack.push(end);
    else if (/^[)\]}>]$/.test(token)) {
      if (stack.pop() !== token) throw new Error(`Unmatched ${token} in ${context}`);
    } else if (!stack.length && token === ",") {
      if (from === i) throw new Error(`Empty member in ${context}`);
      members.push(input.slice(from, i).join(""));
      from = i + 1;
    }
  }
  if (stack.length) throw new Error(`Unterminated member in ${context}`);
  if (from < input.length) members.push(input.slice(from).join(""));
  if (!members.length) throw new Error(`Empty ${context}`);
  return members;
}

function declaration(source: string, name: string) {
  const input = tokens(source);
  let start = -1;
  let depth = 0;
  for (const [i, token] of input.entries()) {
    if (token === "{") depth++;
    else if (token === "}") depth--;
    else if (!depth && ["enum", "struct", "type"].includes(token) && input[i + 1] === name) {
      if (start !== -1) throw new Error(`Multiple top-level declarations named ${name}`);
      start = i;
    }
  }
  if (start === -1) throw new Error(`Missing top-level declaration ${name}`);
  const previous = Math.max(input.lastIndexOf(";", start), input.lastIndexOf("}", start));
  const header = input
    .slice(previous + 1, start)
    .join("")
    .replace(/#\[derive\([\w,:]*\)\]/g, "")
    .replace(/pub(?:\((?:crate|super)\))?$/, "");
  const kind = input[start];
  if (kind === "type") {
    const end = input.indexOf(";", start);
    const alias = input
      .slice(start + 2, end)
      .join("")
      .match(/^=(\w+)<(\w+)>$/);
    if (header || end < 0 || !alias?.[1] || !alias[2]) throw new Error(`Unsupported alias ${name}`);
    return { kind, base: alias[1], argument: alias[2] } as const;
  }
  const generic = input.slice(start + 2, start + 5).join("") === "<P>";
  const open = start + (generic ? 5 : 2);
  const serde = header.match(/^#\[serde\(([^)]*)\)\]$/)?.[1];
  if (input[open] !== "{" || (header && !serde))
    throw new Error(`Unsupported declaration for ${name}: ${header}`);
  depth = 1;
  for (let i = open + 1; i < input.length; i++) {
    if (input[i] === "{") depth++;
    if (input[i] === "}" && --depth === 0) {
      return {
        kind,
        generic,
        rules: serde ? split(tokens(serde), name) : [],
        members: split(input.slice(open + 1, i), name),
      };
    }
  }
  throw new Error(`Unterminated ${name}`);
}

function members(
  source: string,
  kind: "enum" | "struct",
  name: string,
  expected: readonly string[],
  argument?: string,
): string[] {
  const item = declaration(source, name);
  if ("base" in item) {
    if (kind !== "enum" || argument) throw new Error(`Unsupported alias ${name}`);
    return members(source, kind, item.base, expected, item.argument);
  }
  if (
    item.kind !== kind ||
    item.generic !== (argument !== undefined) ||
    item.rules.toSorted().join() !== expected.toSorted().join()
  ) {
    throw new Error(
      `Missing or unsupported serde declaration for ${name}: ${item.rules.join(", ")}`,
    );
  }
  return argument
    ? item.members.map((field) => field.replace(/(?<=[:<])P(?=[>,}]|$)/g, argument))
    : item.members;
}

export const serdeVariants = (source: string, name: string, expected: readonly string[]) =>
  members(source, "enum", name, expected);

const camelCase = (variant: string) => variant.charAt(0).toLowerCase() + variant.slice(1);
const structRules = ['rename_all="camelCase"', "deny_unknown_fields"];
const requestRules = [...structRules, 'tag="op"', 'rename_all_fields="camelCase"'];

const sdkTypes = new Map([
  ["ItemQuery", "ItemQuery"],
  ["Pool", "InventoryPool"],
  ["Slot", "EnhancementSlot"],
  ["MonsterQuery", "MonsterQuery"],
  ["FactionQuery", "FactionQuery"],
  ["ShopItemQuery", "ShopItemQuery"],
  ["Rooms", "Rooms"],
  ["Skill", "Skill"],
  ["Condition", "Condition"],
  ["Value", "Json"],
  ["Json", "Json"],
  ["serde_json::Value", "Json"],
]);

const structs = new Map<string, readonly [string, readonly string[]]>([
  ["RulePatch", ["automation", structRules]],
  ["Registered", ["../automation/quests", structRules]],
  ["Filter", ["events", []]],
  ["loop_taunt::Target", ["loop_taunt", structRules]],
  ["Answered", ["loop_taunt", ["deny_unknown_fields"]]],
  ["Profile", ["../domain/profiles", structRules]],
  ["PriorityStep", ["../domain/profiles", structRules]],
  ["Step", ["../domain/profiles", structRules]],
  ["Trigger", ["../domain/profiles", structRules]],
]);

const enums = new Map<
  string,
  readonly [string, "lowercase" | "UPPERCASE" | "camelCase" | "kebab-case"]
>([
  ["Sender", ["../bridge/packets", "lowercase"]],
  ["Method", ["http", "UPPERCASE"]],
  ["RenderingMode", ["../automation/game_settings", "kebab-case"]],
  ["Boost", ["../domain/player", "camelCase"]],
  ["Action", ["../automation/watchdog", "camelCase"]],
  ["GameEventKind", ["../domain/events", "camelCase"]],
  ["OnCooldown", ["../domain/profiles", "camelCase"]],
]);

type Field = { key: string; type: string; optional: boolean };

function objectType(fields: Field[], context: string) {
  const keys = new Set<string>();
  const parts = fields.map(({ key, type, optional }) => {
    if (keys.has(key)) throw new Error(`Duplicate field ${context}.${key}`);
    keys.add(key);
    return optional ? `${key}?: ${type} | undefined` : `${key}: ${type}`;
  });
  return `{ ${parts.join("; ")} }`;
}

function fieldType(type: string, rule: string | undefined, context: string): string {
  switch (rule) {
    case undefined:
    case "default":
    case "skip_serializing":
      return type;
    case 'default,deserialize_with="present"':
      if (type.startsWith("Option<Option<")) return type.slice(7, -1);
      break;
    case 'default,deserialize_with="rounded"':
      if (type === "Option<u32>") return type;
      break;
    case 'deserialize_with="decimal"':
      if (type === "f64") return "String";
      break;
    case 'default,with="millis",skip_serializing_if="Duration::is_zero"':
      if (type === "Duration") return "u64";
      break;
    case 'default,skip_serializing_if="Vec::is_empty"':
      if (type.startsWith("Vec<")) return type;
      break;
    case 'default,skip_serializing_if="Option::is_none"':
      if (type.startsWith("Option<")) return type;
      break;
  }
  throw new Error(`Unsupported serde rule in ${context}: ${rule} on ${type}`);
}

class WireTypes {
  readonly imports = new Set<string>();
  readonly definitions = new Map<string, string>();
  readonly read: typeof rust;

  constructor(read = rust) {
    this.read = read;
  }

  resolve(type: string, context: string): string {
    const sdk = sdkTypes.get(type);
    if (sdk) {
      this.imports.add(sdk);
      return sdk;
    }
    if (type === "String" || type === "Text") return "string";
    if (type === "bool") return "boolean";
    if (/^(?:[iu](?:8|16|32|64|size)|f32|f64|FeedId|Lease|NonZeroU32|quests::TurnIns)$/.test(type))
      return "number";
    if (type === "serde_json::Map<String,Value>") return "Readonly<Record<string, unknown>>";
    if (type === "ProfileChoice") return `string | ${this.resolve("Profile", context)}`;
    const container = type.match(/^(Option|Vec|HashMap|BTreeMap|serde_json::Map)<(.+)>$/);
    if (container?.[2]) {
      const args = split(tokens(container[2]), context);
      if (args.length === 1 && args[0]) {
        if (container[1] === "Option") {
          const inner = this.resolve(args[0], context);
          return args[0].startsWith("Option<") ? inner : `${inner} | null`;
        }
        if (container[1] === "Vec") return `ReadonlyArray<${this.resolve(args[0], context)}>`;
      } else if (
        args.length === 2 &&
        args[0] === "String" &&
        args[1] &&
        container[1]?.endsWith("Map")
      ) {
        return `Readonly<Record<string, ${this.resolve(args[1], context)}>>`;
      }
    }
    if (type.startsWith("(") && type.endsWith(")")) {
      const tuple = split(tokens(type.slice(1, -1)), context);
      if (tuple.length >= 2)
        return `readonly [${tuple.map((t) => this.resolve(t, context)).join(", ")}]`;
    }
    if (type === "Field" || type === "loop_taunt::Trigger") return this.union(type);
    const name = type.replace(/^loop_taunt::/, "");
    if ((enums.has(type) || structs.has(type)) && this.definitions.has(name)) return name;
    const variants = enums.get(type);
    if (variants) {
      const [path, casing] = variants;
      const values = serdeVariants(this.read(path), type, [`rename_all="${casing}"`]).map(
        (variant) => {
          const value = variant.replace(/^#\[default\]/, "");
          if (!/^[A-Z]\w*$/.test(value)) throw new Error(`Unsupported ${type}::${variant}`);
          switch (casing) {
            case "UPPERCASE":
              return value.toUpperCase();
            case "lowercase":
              return value.toLowerCase();
            case "camelCase":
              return camelCase(value);
            case "kebab-case":
              return value.replace(/(?!^)[A-Z]/g, "-$&").toLowerCase();
          }
        },
      );
      this.definitions.set(type, values.map((v) => JSON.stringify(v)).join(" | "));
      return name;
    }
    const struct = structs.get(type);
    if (struct) {
      const [path, rules] = struct;
      const fields = members(this.read(path), "struct", name, rules);
      this.definitions.set(
        name,
        objectType(this.fields(fields, name, rules.includes('rename_all="camelCase"')), name),
      );
      return name;
    }
    throw new Error(`Unsupported type ${type} in ${context}`);
  }

  union(type: "Field" | "loop_taunt::Trigger"): string {
    const tagged = type === "loop_taunt::Trigger";
    const variants = tagged
      ? serdeVariants(this.read("loop_taunt"), "Trigger", ['tag="type"', ...structRules])
      : serdeVariants(this.read("events"), "Field", ["untagged"]);
    return variants
      .map((variant) => {
        if (!tagged && variant === "Null") return "null";
        const scalar = variant.match(/^[A-Z]\w*\((\w+)\)$/)?.[1];
        if (!tagged && scalar) return this.resolve(scalar, type);
        const parts = variant.match(/^([A-Z]\w*)(?:\{(.+)\})?$/);
        if (!parts?.[1] || (!tagged && !parts[2]))
          throw new Error(`Unsupported ${type}::${variant}`);
        const fields = parts[2] ? this.fields(split(tokens(parts[2]), type), type, false) : [];
        if (tagged)
          fields.unshift({
            key: "type",
            type: JSON.stringify(camelCase(parts[1])),
            optional: false,
          });
        return objectType(fields, type);
      })
      .join(" | ");
  }

  fields(input: string[], context: string, camel = true): Field[] {
    return input.map((field) => {
      const match = field.match(
        /^(?:#\[serde\(([^)]*)\)\])?(?:pub\((?:crate|super)\))?([a-z][a-z0-9]*(?:_[a-z0-9]+)*):(.+)$/,
      );
      if (!match?.[2] || !match[3]) throw new Error(`Unsupported field in ${context}: ${field}`);
      const [, rules, raw, type] = match;
      const rename = rules?.match(/^rename="([A-Za-z_]\w*)"$/)?.[1];
      const key =
        rename ?? (camel ? raw.replace(/_(\w)/g, (_, c: string) => c.toUpperCase()) : raw);
      const optional = type.startsWith("Option<") || rules?.startsWith("default") === true;
      const value = fieldType(type, rename ? undefined : rules, `${context}.${key}`);
      return {
        key,
        optional,
        type: this.resolve(
          context === "Target" && value === "Trigger" ? "loop_taunt::Trigger" : value,
          `${context}.${key}`,
        ),
      };
    });
  }
}

function changeFields(patch: string, types: WireTypes): Field[] {
  const fields = members(
    types.read("automation"),
    "struct",
    "Change",
    ["deny_unknown_fields"],
    patch,
  );
  return fields.flatMap((field) => {
    if (field === `#[serde(flatten)]pub(super)patch:${patch}`) {
      return types.fields(
        members(types.read("../automation/config"), "struct", patch, structRules),
        patch,
      );
    }
    return types.fields([field], "Change", false);
  });
}

export function requestTuples(source: string, name: string, types = new WireTypes()): string[] {
  const operations = new Set<string>();
  return serdeVariants(source, name, requestRules).map((variant) => {
    const match = variant.match(/^([A-Z]\w*)(?:\{(.+)\}|\(Box<(\w+)>\)|\(Change<(\w+)>\))?$/);
    if (!match?.[1]) throw new Error(`Unsupported variant ${name}::${variant}`);
    const operation = camelCase(match[1]);
    const context = `${name}::${match[1]}`;
    if (operations.has(operation)) throw new Error(`Duplicate operation ${context}`);
    operations.add(operation);
    const op = `op: "${operation}"`;
    let fields: Field[];
    if (match[2]) fields = types.fields(split(tokens(match[2]), context), context);
    else if (match[3])
      fields = types.fields(members(source, "struct", match[3], structRules), context);
    else if (match[4]) fields = changeFields(match[4], types);
    else return `[${op}]`;
    for (const { key } of fields) {
      if (key === "op" || key === "domain") throw new Error(`Reserved field ${context}.${key}`);
    }
    const optional = fields.every((field) => field.optional);
    return `[${op}, args${optional ? "?" : ""}: ${objectType(fields, context)}]`;
  });
}

export async function generateWire(read = rust): Promise<string> {
  const calls = serdeVariants(read("calls"), "ScriptRequest", [
    'tag="domain"',
    'rename_all="camelCase"',
  ]);
  const types = new WireTypes(read);
  const domains = new Map<string, string>();
  for (const call of calls) {
    if (call === "#[serde(skip)]Skua(skua::Request)") continue;
    const path = call.match(/^([A-Z]\w*)\((\w+)::(\w+)\)$/);
    if (!path?.[1] || !path[2] || !path[3]) throw new Error(`Unsupported ScriptRequest::${call}`);
    const domain = camelCase(path[1]);
    if (domains.has(domain)) throw new Error(`Duplicate ScriptRequest::${domain}`);
    const source = read(path[2]);
    if (domain === "http") {
      const fields = types.fields(members(source, "struct", path[3], structRules), domain);
      fields.unshift({ key: "domain", type: '"http"', optional: false });
      domains.set(domain, objectType(fields, domain));
    } else {
      domains.set(domain, requestTuples(source, path[3], types).join(" | "));
    }
  }
  const header = types.imports.size
    ? `import type { ${[...types.imports].sort().join(", ")} } from "./mira.ts";`
    : "";
  const source = `${header}

${[...types.definitions].map(([name, type]) => `type ${name} = ${type};`).join("\n")}

export type WireArgs = {
${[...domains].map(([name, args]) => `${name}: ${args};`).join("\n")}
};`;
  const { code, errors } = await format(output.pathname, source);
  if (errors.length) throw new Error(errors.map((e) => e.message).join("\n"));
  return code;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { check: { type: "boolean" } } });
  const code = await generateWire();
  if (!existsSync(output) || readFileSync(output, "utf8") !== code) {
    if (values.check) {
      console.error("Wire types are out of date. Run pnpm gen:wire");
      process.exitCode = 1;
    } else {
      writeFileSync(output, code);
    }
  }
}
