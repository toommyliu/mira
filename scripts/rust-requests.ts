import { readFileSync } from "node:fs";

import { RustModule, split, tokens } from "./rust-wire.ts";

export const rust = (module: string) =>
  readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");

export const camelCase = (variant: string) => variant.charAt(0).toLowerCase() + variant.slice(1);
export const structRules = ['rename_all="camelCase"', "deny_unknown_fields"];
const visibility = /^(?:pub |pub\((?:crate|super)\))/;

const newtypes = new Map<string, readonly [string, ...string[]]>([
  ["scripting::feeds::FeedId", ["u64", "transparent"]],
  ["army::loop_taunt::Lease", ["u64", "transparent"]],
  ["domain::world::MonMapId", ["i32", "transparent"]],
  ["mira_protocol::ids::MonMapId", ["i32", "transparent"]],
  ["domain::profiles::Count", ["f64", 'try_from="f64"']],
  ["domain::profiles::Text", ["String", 'try_from="String"', 'into="String"']],
  ["domain::arguments::Name", ["String", 'from="String"', 'into="String"']],
  ["domain::arguments::Wanted", ["i32", 'from="i32"']],
  ["domain::arguments::Millis", ["u64", 'try_from="f64"', 'into="u64"']],
  ["mira_protocol::model::combat::Skill", ["u8", 'try_from="u8"', 'into="u8"']],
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

export function rename(value: string, casing: string | undefined) {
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

export function checkEnum(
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
        return method === "present" ? type.slice("Option<".length, -1) : "Option<f64>";
      break;
    }
    case 'default,skip_serializing_if="Millis::is_zero"':
      if (module.resolve(type) === "domain::arguments::Millis") return type;
      break;
    case 'deserialize_with="MonMapId::deserialize_query"':
      if (module.resolve(type) === "mira_protocol::ids::MonMapId") return type;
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

export type RustField = { key: string; type: string; optional: boolean; module: RustModule };

export function rustFields(
  module: RustModule,
  input: string[],
  context: string,
  camel = true,
): RustField[] {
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
    return { key, optional, module, type: value };
  });
}

export class RustRequests {
  readonly modules = new Map<string, RustModule>();
  readonly read: typeof rust;

  constructor(read = rust) {
    this.read = read;
  }

  module(path: string): RustModule {
    const cached = this.modules.get(path);
    if (cached) return cached;
    const file = path.startsWith("mira_protocol::")
      ? "../../crates/protocol/src/" + path.slice("mira_protocol::".length).replaceAll("::", "/")
      : path.startsWith("scripting::")
        ? path.slice("scripting::".length).replaceAll("::", "/")
        : "../" + path.replaceAll("::", "/");
    const module = new RustModule(
      path,
      this.read(
        path === "army" || path === "domain" || path === "scripting::skua" ? file + "/mod" : file,
      ),
    );
    this.modules.set(path, module);
    return module;
  }

  private declaration(path: string) {
    const owner = this.module(path.slice(0, path.lastIndexOf("::")));
    const source = owner.resolve(path.slice(path.lastIndexOf("::") + 2));
    return {
      module: this.module(source.slice(0, source.lastIndexOf("::"))),
      name: source.slice(source.lastIndexOf("::") + 2),
    };
  }

  primitive(path: string): string | undefined {
    if (path === "domain::quests::TurnIns") {
      checkEnum(
        this.module("domain::quests"),
        "TurnIns",
        ['from="i32"'],
        ["Exact(i32)", "#[default]Maximum"],
      );
      return "i32";
    }
    const wrapped = newtypes.get(path);
    if (!wrapped) return;
    const [inner, ...rules] = wrapped;
    const { module, name } = this.declaration(path);
    const members = module.members("newtype", name, rules);
    if (
      members.length !== 1 ||
      members[0]?.replace(visibility, "") !== inner ||
      module.resolve(inner) !== inner
    )
      throw new Error(`Unsupported ${path} newtype: ${members.join(", ")}`);
    return inner;
  }

  enumValues(path: string) {
    const casing = enums.get(path);
    if (!casing) return;
    const { module, name } = this.declaration(path);
    return module.members("enum", name, [`rename_all="${casing}"`]).map((variant) => {
      const member = variant.replace(/^#\[default\]/, "");
      if (!/^[A-Z]\w*$/.test(member)) throw new Error(`Unsupported ${name}::${variant}`);
      return { member, value: rename(member, casing) };
    });
  }

  domains() {
    const calls = this.module("scripting::calls");
    const domains = new Set<string>();
    return calls
      .members("enum", "ScriptRequest", ['tag="domain"', 'rename_all="camelCase"'])
      .map((call) => {
        const skua = call === "#[serde(skip)]Skua(skua::Request)";
        const path = (skua ? call.slice("#[serde(skip)]".length) : call).match(
          /^([A-Z]\w*)\((\w+)::(\w+)\)$/,
        );
        if (!path?.[1] || !path[2] || !path[3])
          throw new Error(`Unsupported ScriptRequest::${call}`);
        const domain = camelCase(path[1]);
        if (domains.has(domain)) throw new Error(`Duplicate ScriptRequest::${domain}`);
        domains.add(domain);
        const origin = calls.resolve(path[2]);
        if (!/^scripting(?:::\w+)+$/.test(origin))
          throw new Error(`Unsupported ScriptRequest module ${origin}`);
        return { domain, origin, name: path[3], skua };
      });
  }

  private change(module: RustModule, patch: string): RustField[] {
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
        ? rustFields(config, config.members("struct", name, structRules), name)
        : rustFields(wrapper, [field], "Change", false),
    );
  }

  variants(module: RustModule, name: string, tag: "op" | "kind" = "op") {
    const rules = [...structRules, `tag="${tag}"`, 'rename_all_fields="camelCase"'];
    const operations = new Set<string>();
    return module.members("enum", name, rules).map((variant) => {
      const match = variant.match(/^([A-Z]\w*)(?:\{(.+)\}|\(Box<(\w+)>\)|\(Change<(\w+)>\))?$/);
      if (!match?.[1]) throw new Error(`Unsupported variant ${name}::${variant}`);
      const operation = camelCase(match[1]);
      const context = `${module.path}::${name}::${match[1]}`;
      if (operations.has(operation)) throw new Error(`Duplicate operation ${context}`);
      operations.add(operation);
      let fields: RustField[];
      if (match[2]) fields = rustFields(module, split(tokens(match[2]), context), context);
      else if (match[3]) {
        if (module.resolve("Box") !== "Box") throw new Error(`Unsupported Box in ${context}`);
        fields = rustFields(module, module.members("struct", match[3], structRules), context);
      } else if (match[4]) fields = this.change(module, match[4]);
      else fields = [];
      for (const { key } of fields) {
        if (key === tag || key === "domain" || key === "toJSON")
          throw new Error(`Reserved field ${context}.${key}`);
      }
      return { operation, context, fields };
    });
  }
}
