import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { isDeepStrictEqual, parseArgs } from "node:util";

import { format } from "oxfmt";

import { eventFields } from "./event-fields.ts";
import { Replies } from "./rust-replies.ts";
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
  ["scripting::events::WireFilter", ["deny_unknown_fields"]],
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
  ["domain::arguments::Name", ["String", 'from="String"', 'into="String"']],
  ["domain::arguments::Wanted", ["i32", 'from="i32"']],
  ["domain::arguments::Millis", ["u64", 'try_from="f64"', 'into="u64"']],
  ["domain::combat::Skill", ["u8", 'try_from="u8"', 'into="u8"']],
  ["domain::rooms::PrivateRoom", ["u32", 'try_from="u32"', 'into="u32"']],
]);

type Casing = "lowercase" | "UPPERCASE" | "camelCase" | "kebab-case";
const enums = new Map<string, Casing>([
  ["bridge::packets::Sender", "lowercase"],
  ["scripting::http::Method", "UPPERCASE"],
  ["automation::game_settings::RenderingMode", "kebab-case"],
  ["domain::player::Boost", "camelCase"],
  ["automation::watchdog::WatchdogAction", "camelCase"],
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

type Fields = { readonly [key: string]: Shape };
type Variants = { readonly [value: string]: Fields };
type Shape = "scalar" | "json" | readonly [Shape] | readonly [tag: string, Variants] | Fields;
type Wire = { type: string; shape: Shape };
type Field = Wire & { key: string; optional: boolean };

const scalar = (type: string): Wire => ({ type, shape: "scalar" });
const isFields = (shape: Shape): shape is Fields =>
  typeof shape === "object" && !Array.isArray(shape);

function objectType(fields: Field[], context: string): { type: string; shape: Fields } {
  const shape: Record<string, Shape> = {};
  const parts = fields.map((field) => {
    if (Object.hasOwn(shape, field.key)) throw new Error(`Duplicate field ${context}.${field.key}`);
    shape[field.key] = field.shape;
    return field.optional
      ? `${field.key}?: ${field.type} | undefined`
      : `${field.key}: ${field.type}`;
  });
  return { type: `{ ${parts.join("; ")} }`, shape };
}

function unionShape(shapes: Shape[], context: string): Shape {
  const nested = shapes.filter((shape) => shape !== "scalar");
  if (nested.length === 0) return "scalar";
  if (nested.length === 1 && nested[0]) return nested[0];
  const merged: Record<string, Shape> = {};
  for (const shape of nested) {
    if (!isFields(shape)) throw new Error(`Unsupported union in ${context}`);
    for (const [key, field] of Object.entries(shape)) {
      if (Object.hasOwn(merged, key) && !isDeepStrictEqual(merged[key], field))
        throw new Error(`Conflicting field ${context}.${key}`);
      merged[key] = field;
    }
  }
  return merged;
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
        type.startsWith(method === "present" ? "Option<" : "Option<u32>")
      )
        return method === "present" ? type.slice("Option<".length, -1) : type;
      break;
    }
    case 'default,skip_serializing_if="Millis::is_zero"':
      if (module.resolve(type) === "domain::arguments::Millis") return type;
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

type Request = { operation: string; tuple: string; fields?: Fields; payload?: string };

function printer(definitions: Map<string, Wire>) {
  const names = new Map<Shape, string>();
  const constants: string[] = [];
  const print = (shape: Shape): string => {
    if (typeof shape === "string") return JSON.stringify(shape);
    return names.get(shape) ?? literal(shape);
  };
  const literal = (shape: Exclude<Shape, string>): string => {
    if (!isFields(shape))
      return shape.length === 1
        ? `[${print(shape[0])}]`
        : `[${JSON.stringify(shape[0])}, ${literal(shape[1])}]`;
    const fields = Object.entries(shape).map(
      ([key, field]) => `${JSON.stringify(key)}: ${print(field)}`,
    );
    return `{ ${fields.join(", ")} }`;
  };
  for (const [path, { shape }] of definitions) {
    if (typeof shape === "string" || names.has(shape)) continue;
    const name = camelCase(path.slice(path.lastIndexOf("::") + 2));
    constants.push(`const ${name} = ${literal(shape)} as const;`);
    names.set(shape, name);
  }
  return { constants, literal };
}

class WireTypes {
  readonly imports = new Set<string>();
  readonly definitions = new Map<string, Wire>();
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
    const module = new RustModule(
      path,
      this.read(path === "army" || path === "domain" ? file + "/mod" : file),
    );
    this.modules.set(path, module);
    return module;
  }

  resolve(module: RustModule, type: string, context: string): Wire {
    if (type.startsWith("(") && type.endsWith(")")) {
      const tuple = split(tokens(type.slice(1, -1)), context).map((t) =>
        this.resolve(module, t, context),
      );
      if (tuple.length >= 2)
        return {
          type: `readonly [${tuple.map((item) => item.type).join(", ")}]`,
          shape: [
            unionShape(
              tuple.map((item) => item.shape),
              context,
            ),
          ],
        };
    }
    const container = type.match(/^([\w:]+)<(.+)>$/);
    if (container?.[1] && container[2]) {
      const kind = module.resolve(container[1], context);
      const args = split(tokens(container[2]), context);
      if (args.length === 1 && args[0]) {
        if (kind === "Option") {
          const inner = this.resolve(module, args[0], context);
          return { ...inner, type: `${inner.type} | null` };
        }
        if (kind === "Vec") {
          const item = this.resolve(module, args[0], context);
          return { type: `ReadonlyArray<${item.type}>`, shape: [item.shape] };
        }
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
        const { type: value } = this.resolve(module, args[1], context);
        return { type: `Readonly<Record<string, ${value}>>`, shape: "json" };
      }
      throw new Error(`Unsupported container ${type} in ${context}`);
    }
    const path = module.resolve(type, context);
    if (path === "String") return scalar("string");
    if (path === "bool") return scalar("boolean");
    if (/^(?:[iu](?:8|16|32|64|size)|f32|f64|std::num::NonZeroU32)$/.test(path))
      return scalar("number");
    if (path === "serde_json::Value") {
      this.imports.add("Json");
      return { type: "Json", shape: "json" };
    }
    if (path === "army::Lease") {
      const origin = this.module("army").resolve("Lease");
      if (origin !== "army::loop_taunt::Lease")
        throw new Error(`Unexpected army::Lease re-export: ${origin}`);
      return this.named(origin, context);
    }
    return this.named(path, context);
  }

  named(path: string, context: string): Wire {
    const name = path.slice(path.lastIndexOf("::") + 2);
    const defined = this.definitions.get(path);
    if (defined) return { type: name, shape: defined.shape };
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
          scalar(Array.from({ length: Number(maximum) + 1 }, (_, i) => i).join(" | ")),
        );
        return scalar("Skill");
      }
      return this.resolve(module, inner, context);
    }
    if (path === "domain::quests::TurnIns") {
      checkEnum(this.module(owner), name, ['from="i32"'], ["Exact(i32)", "#[default]Maximum"]);
      return scalar("number");
    }
    if (path === "domain::profiles::Amount") {
      checkEnum(this.module(owner), name, [], ["Points(u32)", "Percent(u8)"]);
      this.imports.add("Amount");
      return scalar("Amount");
    }
    if (path === "domain::profiles::ProfileChoice") {
      const module = this.module(owner);
      checkEnum(module, name, [], ["Named(Name)", "Inline(Profile)"]);
      const { type: named } = this.resolve(module, "Name", context);
      const inline = this.resolve(module, "Profile", context);
      return { ...inline, type: `${named} | ${inline.type}` };
    }
    const casing = enums.get(path);
    const rules = structs.get(path);
    let definition: Wire;
    if (casing) {
      const values = this.module(owner)
        .members("enum", name, [`rename_all="${casing}"`])
        .map((variant) => {
          const value = variant.replace(/^#\[default\]/, "");
          if (!/^[A-Z]\w*$/.test(value)) throw new Error(`Unsupported ${name}::${variant}`);
          return JSON.stringify(rename(value, casing));
        });
      definition = scalar(values.join(" | "));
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
        case "scripting::events::Filter": {
          const module = this.module(owner);
          module.members("struct", name, ['try_from="WireFilter"']);
          return this.named(module.resolve("WireFilter"), context);
        }
        case "scripting::events::Field":
          definition = this.union(this.module(owner), name, ["untagged", "deny_unknown_fields"]);
          break;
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
    return { type: name, shape: definition.shape };
  }

  union(module: RustModule, name: string, rules: string[]): Wire {
    const tag = rules.find((rule) => rule.startsWith("tag="))?.match(/^tag="(\w+)"$/)?.[1];
    const casing = rules
      .find((rule) => rule.startsWith("rename_all="))
      ?.match(/^rename_all="(.+)"$/)?.[1];
    const variants: Record<string, Fields> = {};
    const values = module.members("enum", name, rules).map((variant) => {
      if (!tag && variant === "Null") return scalar("null");
      const inner = variant.match(/^[A-Z]\w*\((\w+)\)$/)?.[1];
      if (!tag && inner) return this.resolve(module, inner, name);
      const parts = variant.match(/^([A-Z]\w*)(?:\{(.+)\})?$/);
      if (!parts?.[1] || (!tag && !parts[2])) throw new Error(`Unsupported ${name}::${variant}`);
      const fields = parts[2] ? split(tokens(parts[2]), name) : [];
      let bound: string | undefined;
      if (name === "Condition") {
        const inner = fields.at(-1)?.match(/^#\[serde\(flatten\)\]bound:Bound<(\w+)>$/)?.[1];
        if (!inner) throw new Error(`Unsupported bound in ${name}::${variant}`);
        fields.pop();
        checkEnum(module, "Bound", ['rename_all="camelCase"'], ["AtMost(T)", "AtLeast(T)"], "T");
        this.imports.add("Bound");
        bound = this.resolve(module, inner, name).type;
      }
      const output = this.fields(
        module,
        fields,
        name,
        rules.includes('rename_all_fields="camelCase"'),
      );
      const value = tag && rename(parts[1], casing);
      if (value) output.unshift({ key: tag, ...scalar(JSON.stringify(value)), optional: false });
      const plain = objectType(output, name);
      const { type, shape } =
        bound === undefined
          ? plain
          : {
              type: `${plain.type} & Bound<${bound}>`,
              shape: { ...plain.shape, atMost: "scalar", atLeast: "scalar" } as const,
            };
      if (value) variants[value] = shape;
      return { type, shape };
    });
    return {
      type: [...new Set(values.map((value) => value.type))].join(" | "),
      shape: tag
        ? [tag, variants]
        : unionShape(
            values.map((value) => value.shape),
            name,
          ),
    };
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
      return { key, optional, ...this.resolve(module, value, `${context}.${key}`) };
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

  requests(module: RustModule, name: string): Request[] {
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
      else return { operation, tuple: `[${op}]` };
      for (const { key } of fields) {
        if (key === "op" || key === "domain" || key === "toJSON")
          throw new Error(`Reserved field ${context}.${key}`);
      }
      const optional = fields.every((field) => field.optional);
      const { type, shape } = objectType(fields, context);
      return {
        operation,
        tuple: `[${op}, args${optional ? "?" : ""}: ${type}]`,
        fields: shape,
        payload: type,
      };
    });
  }
}

export function requestTuples(source: string): string[] {
  return new WireTypes()
    .requests(new RustModule("scripting::Request", source), "Request")
    .map(({ tuple }) => tuple);
}

export async function generateWire(read = rust): Promise<string> {
  const types = new WireTypes(read);
  const calls = types.module("scripting::calls");
  const domains = new Map<string, string>();
  const replies = new Replies((path) => types.module(path), rename);
  const results = new Map<string, string>();
  const operations = new Map<string, Request[]>();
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
      fields.unshift({ key: "domain", ...scalar('"http"'), optional: false });
      domains.set(domain, objectType(fields, domain).type);
      results.set(domain, replies.operations(module, path[3], ["http"]));
    } else {
      const requests = types.requests(module, path[3]);
      operations.set(domain, requests);
      results.set(
        domain,
        replies.operations(
          module,
          path[3],
          requests.map(({ operation }) => operation),
        ),
      );
      domains.set(domain, requests.map(({ tuple }) => tuple).join(" | "));
    }
  }
  const dialog = types.module("scripting::dialog");
  const dialogs = types.requests(dialog, "Request");
  const answers = replies.operations(
    dialog,
    "Request",
    dialogs.map(({ operation }) => operation),
  );
  const header = types.imports.size
    ? `import type { ${[...types.imports].sort().join(", ")} } from "./mira.ts";`
    : "";
  const names = new Set([...types.imports, "WireArgs"]);
  const definitions = [...types.definitions].map(([path, { type }]) => {
    const name = path.slice(path.lastIndexOf("::") + 2);
    if (names.has(name)) throw new Error(`Duplicate wire type ${name} from ${path}`);
    names.add(name);
    return `type ${name} = ${type};`;
  });
  const { constants, literal } = printer(types.definitions);
  const table = [...operations].map(([domain, requests]) => {
    const picked = requests.flatMap(({ operation, fields }) =>
      fields ? [`${operation}: ${literal(fields)}`] : [],
    );
    return `${domain}: { ${picked.join(", ")} },`;
  });
  const filters = domains.has("events")
    ? `export const eventFields = ${JSON.stringify(eventFields(read).schema)} as const;`
    : "";
  const source = `import type { Equals } from "effect/Types";
import type * as Sdk from "./mira.ts";
${header}

${definitions.join("\n")}

${filters}

export type WireFields = { readonly [key: string]: WireShape };
export type WireShape =
  | "scalar"
  | "json"
  | readonly [WireShape]
  | readonly [tag: string, variants: { readonly [value: string]: WireFields }]
  | WireFields;

${constants.join("\n")}

export const wireFields: {
  readonly [D in Exclude<keyof WireArgs, "http">]: { readonly [op: string]: WireFields };
} = {
${table.join("\n")}
};

${replies.contracts()}

export type DialogRequest = ${dialogs.map(({ operation, payload }) => `{op:"${operation}"}${payload ? " & " + payload : ""}`).join(" | ")};
export type DialogReply = ${answers};

export type WireReply = {
${[...results].map(([name, type]) => `${name}: ${type};`).join("\n")}
};

export type WireArgs = {
${[...domains].map(([name, args]) => `${name}: ${args};`).join("\n")}
};`;
  const { code, errors } = await format(output.pathname, source);
  if (errors.length) throw new Error(errors.map((e) => e.message).join("\n"));
  return code;
}

if (import.meta.main) {
  const { values } = parseArgs({ options: { check: { type: "boolean" } } });
  const fields = new URL("../src/scripting/events/fields.rs", import.meta.url);
  for (const [file, code] of [
    [output, await generateWire()],
    [fields, eventFields(rust).rust],
  ] as const) {
    if (existsSync(file) && readFileSync(file, "utf8") === code) continue;
    if (values.check) {
      console.error(`${file.pathname} is out of date. Run pnpm gen:wire`);
      process.exitCode = 1;
    } else {
      writeFileSync(file, code);
    }
  }
}
