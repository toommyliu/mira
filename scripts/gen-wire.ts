import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";

import { format } from "oxfmt";

import { RustModule, split, tokens } from "./rust-wire.ts";

const output = new URL("../packages/mira/src/wire.generated.ts", import.meta.url);
const rust = (module: string) =>
  readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");

const camelCase = (variant: string) => variant.charAt(0).toLowerCase() + variant.slice(1);
const structRules = ['rename_all="camelCase"', "deny_unknown_fields"];
const requestRules = [...structRules, 'tag="op"', 'rename_all_fields="camelCase"'];
const visibility = /^(?:pub |pub\((?:crate|super)\))/;

const structs = new Map<string, readonly string[]>([
  ["scripting::automation::RulePatch", structRules],
  ["automation::quests::Registered", structRules],
  ["scripting::events::Filter", []],
  ["scripting::loop_taunt::Target", structRules],
  ["scripting::loop_taunt::Answered", ["deny_unknown_fields"]],
  ["domain::profiles::Profile", structRules],
  ["domain::profiles::PriorityStep", structRules],
  ["domain::profiles::Step", structRules],
  ["domain::profiles::Trigger", structRules],
]);

const newtypes = new Map<string, readonly [string, ...string[]]>([
  ["scripting::feeds::FeedId", ["u64", "transparent"]],
  ["army::loop_taunt::Lease", ["u64", "transparent"]],
  ["domain::world::MonMapId", ["i32", "transparent"]],
  ["domain::profiles::Count", ["f64", 'try_from="f64"']],
  ["domain::profiles::Text", ["String", 'try_from="String"', 'into="String"']],
  ["domain::combat::Skill", ["u8", 'try_from="u8"', 'into="u8"']],
  ["domain::rooms::PrivateRoom", ["u32", 'try_from="u32"', 'into="u32"']],
]);

type Casing = "lowercase" | "UPPERCASE" | "camelCase" | "kebab-case";
const watchdogAction = "automation::watchdog::WatchdogAction";
const enums = new Map<string, Casing>([
  ["bridge::packets::Sender", "lowercase"],
  ["scripting::http::Method", "UPPERCASE"],
  ["automation::game_settings::RenderingMode", "kebab-case"],
  ["domain::player::Boost", "camelCase"],
  [watchdogAction, "camelCase"],
  ["domain::events::GameEventKind", "camelCase"],
  ["domain::profiles::OnCooldown", "camelCase"],
  ["domain::profiles::Who", "camelCase"],
  ["domain::profiles::Holder", "camelCase"],
  ["domain::profiles::Measure", "camelCase"],
  ["domain::inventory::Pool", "lowercase"],
  ["domain::enhancements::Slot", "lowercase"],
]);

function rename(value: string, casing: string | undefined) {
  switch (casing) {
    case "UPPERCASE":
      return value.toUpperCase();
    case "lowercase":
      return value.toLowerCase();
    case "camelCase":
      return camelCase(value);
    case "kebab-case":
      return value.replace(/(?!^)[A-Z]/g, "-$&").toLowerCase();
    default:
      throw new Error(`Unsupported rename_all rule for ${value}: ${casing}`);
  }
}

function checkEnum(
  module: RustModule,
  name: string,
  rules: string[],
  variants: string[],
  argument?: string,
) {
  const actual = module.members("enum", name, rules, argument);
  if (actual.length !== variants.length || actual.some((v, i) => v !== variants[i])) {
    throw new Error(`Unsupported ${module.path}::${name} variants: ${actual.join(", ")}`);
  }
}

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

function fieldType(
  module: RustModule,
  type: string,
  rule: string | undefined,
  context: string,
): string {
  switch (rule) {
    case undefined:
    case "default":
    case "skip_serializing":
      return type;
    case 'default,deserialize_with="present"':
    case 'default,deserialize_with="rounded"': {
      const method = rule.includes("present") ? "present" : "rounded";
      if (
        (module.path === "automation::config" ||
          module.resolve(method) === `automation::config::${method}`) &&
        (method === "present" ? type.startsWith("Option<Option<") : type === "Option<u32>")
      )
        return type;
      break;
    }
    case 'deserialize_with="decimal"':
      if (module.path === "scripting::events" && type === "f64") return "String";
      break;
    case 'default,with="millis",skip_serializing_if="Duration::is_zero"':
      if (module.path === "domain::profiles" && module.resolve(type) === "std::time::Duration")
        return "u64";
      break;
    case 'deserialize_with="MonMapId::deserialize_query",serialize_with="MonMapId::serialize_number"':
      if (module.resolve(type) === "domain::world::MonMapId") return type;
      break;
    case 'default,skip_serializing_if="Measure::is_stacks"':
      if (module.resolve(type) === "domain::profiles::Measure") return type;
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
  readonly modules = new Map<string, RustModule>();
  readonly read: typeof rust;

  constructor(read = rust) {
    this.read = read;
  }

  module(path: string): RustModule {
    const cached = this.modules.get(path);
    if (cached) return cached;
    const file = path.startsWith("scripting::")
      ? path.slice("scripting::".length)
      : "../" + path.replaceAll("::", "/");
    const module = new RustModule(path, this.read(path === "army" ? "../army/mod" : file));
    this.modules.set(path, module);
    return module;
  }

  resolve(module: RustModule, type: string, context: string): string {
    if (type.startsWith("(") && type.endsWith(")")) {
      const tuple = split(tokens(type.slice(1, -1)), context);
      if (tuple.length >= 2)
        return `readonly [${tuple.map((t) => this.resolve(module, t, context)).join(", ")}]`;
    }
    const container = type.match(/^([\w:]+)<(.+)>$/);
    if (container?.[1] && container[2]) {
      const kind = module.resolve(container[1], context);
      const args = split(tokens(container[2]), context);
      if (args.length === 1 && args[0]) {
        if (kind === "Option") {
          const inner = this.resolve(module, args[0], context);
          return args[0].startsWith("Option<") ? inner : `${inner} | null`;
        }
        if (kind === "Vec") return `ReadonlyArray<${this.resolve(module, args[0], context)}>`;
      }
      if (
        ["std::collections::HashMap", "std::collections::BTreeMap", "serde_json::Map"].includes(
          kind,
        ) &&
        args.length === 2 &&
        args[0] &&
        module.resolve(args[0]) === "String" &&
        args[1]
      ) {
        return `Readonly<Record<string, ${this.resolve(module, args[1], context)}>>`;
      }
      throw new Error(`Unsupported container ${type} in ${context}`);
    }
    const path = module.resolve(type, context);
    if (path === "String") return "string";
    if (path === "bool") return "boolean";
    if (/^(?:[iu](?:8|16|32|64|size)|f32|f64|std::num::NonZeroU32)$/.test(path)) return "number";
    if (path === "serde_json::Value") {
      this.imports.add("Json");
      return "Json";
    }
    if (path === "army::Lease") {
      const origin = this.module("army").resolve("Lease");
      if (origin !== "army::loop_taunt::Lease")
        throw new Error(`Unexpected army::Lease re-export: ${origin}`);
      return this.named(origin, context);
    }
    return this.named(path, context);
  }

  named(path: string, context: string): string {
    const name = path.slice(path.lastIndexOf("::") + 2);
    if (this.definitions.has(path)) return name;
    const owner = path.slice(0, path.lastIndexOf("::"));
    const wrapped = newtypes.get(path);
    if (wrapped) {
      const [inner, ...rules] = wrapped;
      const module = this.module(owner);
      const members = module.members("newtype", name, rules);
      if (
        members.length !== 1 ||
        members[0]?.replace(visibility, "") !== inner ||
        module.resolve(inner) !== inner
      )
        throw new Error(`Unsupported ${path} newtype: ${members.join(", ")}`);
      if (path === "domain::combat::Skill") {
        const conversion = module.implementation("TryFrom<u8> for Skill");
        const maximum = conversion.match(
          /^type Error=String;fn try_from\((\w+):u8\)->Result<Self,Self::Error>\{if \1<=(\d+)\{Ok\(Skill\(\1\)\)\}else\{Err\(format!\(".*"\)\)\}\}$/,
        )?.[2];
        if (!maximum || Number(maximum) > 255)
          throw new Error(`Unsupported Skill conversion: ${conversion}`);
        this.definitions.set(
          path,
          Array.from({ length: Number(maximum) + 1 }, (_, i) => i).join(" | "),
        );
        return "Skill";
      }
      return this.resolve(module, inner, context);
    }
    if (path === "domain::quests::TurnIns") {
      checkEnum(this.module(owner), name, ['from="i32"'], ["Exact(i32)", "#[default]Maximum"]);
      return "number";
    }
    if (path === "domain::profiles::Amount") {
      checkEnum(this.module(owner), name, [], ["Points(u32)", "Percent(u8)"]);
      this.imports.add("Amount");
      return "Amount";
    }
    if (path === "domain::profiles::ProfileChoice") {
      const module = this.module(owner);
      checkEnum(module, name, [], ["Named(String)", "Inline(Profile)"]);
      return `${this.resolve(module, "String", context)} | ${this.resolve(module, "Profile", context)}`;
    }
    const casing = enums.get(path);
    const rules = structs.get(path);
    let definition: string;
    if (casing) {
      const attributes = [`rename_all="${casing}"`];
      if (path === watchdogAction) attributes.push('expecting="enum Action"');
      const values = this.module(owner)
        .members("enum", name, attributes)
        .map((variant) => {
          const value = variant.replace(/^#\[default\]/, "");
          if (!/^[A-Z]\w*$/.test(value)) throw new Error(`Unsupported ${name}::${variant}`);
          return JSON.stringify(rename(value, casing));
        });
      definition = values.join(" | ");
    } else if (rules) {
      const module = this.module(owner);
      const fields = module.members("struct", name, rules);
      definition = objectType(
        this.fields(module, fields, name, rules.includes('rename_all="camelCase"')),
        name,
      );
    } else {
      switch (path) {
        case "scripting::loop_taunt::Trigger":
          return this.union(this.module(owner), name, ['tag="type"', ...structRules]);
        case "scripting::events::Field":
        case "domain::inventory::ItemQuery":
        case "domain::player::FactionQuery":
        case "domain::shops::ShopItemQuery":
          definition = this.union(this.module(owner), name, ["untagged"]);
          break;
        case "domain::world::MonsterQuery":
          definition = this.union(this.module(owner), name, [
            "untagged",
            'rename_all_fields="camelCase"',
          ]);
          break;
        case "domain::rooms::Rooms":
          definition = this.union(this.module(owner), name, [
            'tag="kind"',
            'rename_all="kebab-case"',
          ]);
          break;
        case "domain::profiles::Condition":
          definition = this.union(this.module(owner), name, [
            'tag="type"',
            'rename_all="camelCase"',
            'rename_all_fields="camelCase"',
          ]);
          break;
        default:
          throw new Error(`Unsupported type ${path} in ${context}`);
      }
    }
    this.definitions.set(path, definition);
    return name;
  }

  union(module: RustModule, name: string, rules: string[]): string {
    const tag = rules.find((rule) => rule.startsWith("tag="))?.match(/^tag="(\w+)"$/)?.[1];
    const casing = rules
      .find((rule) => rule.startsWith("rename_all="))
      ?.match(/^rename_all="(.+)"$/)?.[1];
    const values = module.members("enum", name, rules).map((variant) => {
      if (!tag && variant === "Null") return "null";
      const scalar = variant.match(/^[A-Z]\w*\((\w+)\)$/)?.[1];
      if (!tag && scalar) return this.resolve(module, scalar, name);
      const parts = variant.match(/^([A-Z]\w*)(?:\{(.+)\})?$/);
      if (!parts?.[1] || (!tag && !parts[2])) throw new Error(`Unsupported ${name}::${variant}`);
      const fields = parts[2] ? split(tokens(parts[2]), name) : [];
      let bound = "";
      if (name === "Condition") {
        const inner = fields.at(-1)?.match(/^#\[serde\(flatten\)\]bound:Bound<(\w+)>$/)?.[1];
        if (!inner) throw new Error(`Unsupported bound in ${name}::${variant}`);
        fields.pop();
        checkEnum(module, "Bound", ['rename_all="camelCase"'], ["AtMost(T)", "AtLeast(T)"], "T");
        this.imports.add("Bound");
        bound = ` & Bound<${this.resolve(module, inner, name)}>`;
      }
      const output = this.fields(
        module,
        fields,
        name,
        rules.includes('rename_all_fields="camelCase"'),
      );
      if (tag)
        output.unshift({
          key: tag,
          type: JSON.stringify(rename(parts[1], casing)),
          optional: false,
        });
      return objectType(output, name) + bound;
    });
    return [...new Set(values)].join(" | ");
  }

  fields(module: RustModule, input: string[], context: string, camel = true): Field[] {
    return input.map((field) => {
      const attribute = field.match(/^#\[serde\(([^)]*)\)\]/);
      const rules = attribute?.[1];
      const raw = field.slice(attribute?.[0].length ?? 0).replace(visibility, "");
      const match = raw.match(/^([a-z][a-z0-9]*(?:_[a-z0-9]+)*):(.+)$/);
      if (!match?.[1] || !match[2]) throw new Error(`Unsupported field in ${context}: ${field}`);
      const [, keyName, type] = match;
      const rename = rules?.match(/^rename="([A-Za-z_]\w*)"$/)?.[1];
      const key =
        rename ?? (camel ? keyName.replace(/_(\w)/g, (_, c: string) => c.toUpperCase()) : keyName);
      const optional = type.startsWith("Option<") || rules?.startsWith("default") === true;
      const value = fieldType(module, type, rename ? undefined : rules, `${context}.${key}`);
      return { key, optional, type: this.resolve(module, value, `${context}.${key}`) };
    });
  }

  change(module: RustModule, patch: string): Field[] {
    const path = module.resolve(patch);
    if (
      module.resolve("Change") !== "scripting::automation::Change" ||
      !/^automation::config::\w+Patch$/.test(path)
    )
      throw new Error(`Unsupported Change<${path}> in ${module.path}`);
    const wrapper = this.module("scripting::automation");
    const fields = wrapper.members("struct", "Change", ["deny_unknown_fields"], patch);
    const config = this.module("automation::config");
    const name = path.slice(path.lastIndexOf("::") + 2);
    const flattened = fields.filter((field) => field.startsWith("#[serde(flatten)]"));
    if (
      flattened.length !== 1 ||
      flattened[0]?.slice("#[serde(flatten)]".length).replace(visibility, "") !== `patch:${patch}`
    )
      throw new Error(`Unsupported Change flatten fields: ${fields.join(", ")}`);
    return fields.flatMap((field) =>
      field === flattened[0]
        ? this.fields(config, config.members("struct", name, structRules), name)
        : this.fields(wrapper, [field], "Change", false),
    );
  }

  requests(module: RustModule, name: string): string[] {
    const operations = new Set<string>();
    return module.members("enum", name, requestRules).map((variant) => {
      const match = variant.match(/^([A-Z]\w*)(?:\{(.+)\}|\(Box<(\w+)>\)|\(Change<(\w+)>\))?$/);
      if (!match?.[1]) throw new Error(`Unsupported variant ${name}::${variant}`);
      const operation = camelCase(match[1]);
      const context = `${module.path}::${name}::${match[1]}`;
      if (operations.has(operation)) throw new Error(`Duplicate operation ${context}`);
      operations.add(operation);
      const op = `op: "${operation}"`;
      let fields: Field[];
      if (match[2]) fields = this.fields(module, split(tokens(match[2]), context), context);
      else if (match[3]) {
        if (module.resolve("Box") !== "Box") throw new Error(`Unsupported Box in ${context}`);
        fields = this.fields(module, module.members("struct", match[3], structRules), context);
      } else if (match[4]) fields = this.change(module, match[4]);
      else return `[${op}]`;
      for (const { key } of fields) {
        if (key === "op" || key === "domain" || key === "toJSON")
          throw new Error(`Reserved field ${context}.${key}`);
      }
      const optional = fields.every((field) => field.optional);
      return `[${op}, args${optional ? "?" : ""}: ${objectType(fields, context)}]`;
    });
  }
}

export function requestTuples(source: string, name: string): string[] {
  return new WireTypes().requests(new RustModule(`scripting::${name}`, source), name);
}

export async function generateWire(read = rust): Promise<string> {
  const types = new WireTypes(read);
  const calls = types.module("scripting::calls");
  const domains = new Map<string, string>();
  for (const call of calls.members("enum", "ScriptRequest", [
    'tag="domain"',
    'rename_all="camelCase"',
  ])) {
    if (call === "#[serde(skip)]Skua(skua::Request)") continue;
    const path = call.match(/^([A-Z]\w*)\((\w+)::(\w+)\)$/);
    if (!path?.[1] || !path[2] || !path[3]) throw new Error(`Unsupported ScriptRequest::${call}`);
    const domain = camelCase(path[1]);
    if (domains.has(domain)) throw new Error(`Duplicate ScriptRequest::${domain}`);
    const origin = calls.resolve(path[2]);
    if (!/^scripting::\w+$/.test(origin))
      throw new Error(`Unsupported ScriptRequest module ${origin}`);
    const module = types.module(origin);
    if (domain === "http") {
      const fields = types.fields(module, module.members("struct", path[3], structRules), domain);
      fields.unshift({ key: "domain", type: '"http"', optional: false });
      domains.set(domain, objectType(fields, domain));
    } else {
      domains.set(domain, types.requests(module, path[3]).join(" | "));
    }
  }
  const header = types.imports.size
    ? `import type { ${[...types.imports].sort().join(", ")} } from "./mira.ts";`
    : "";
  const names = new Set([...types.imports, "WireArgs"]);
  const definitions = [...types.definitions].map(([path, type]) => {
    const name = path.slice(path.lastIndexOf("::") + 2);
    if (names.has(name)) throw new Error(`Duplicate wire type ${name} from ${path}`);
    names.add(name);
    return `type ${name} = ${type};`;
  });
  const source = `${header}

${definitions.join("\n")}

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
