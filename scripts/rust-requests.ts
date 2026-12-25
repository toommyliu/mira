import { readFileSync } from "node:fs";

import { RustModule, split, tokens } from "./rust-wire.ts";

export const rust = (module: string) =>
  readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");

export const camelCase = (variant: string) => variant.charAt(0).toLowerCase() + variant.slice(1);
export const structRules = ['rename_all="camelCase"', "deny_unknown_fields"];
export const visibility = /^(?:pub |pub\((?:crate|super)\))/;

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
    case 'deserialize_with="decimal"':
      if (module.path === "scripting::events" && type === "f64") return "String";
      break;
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
    const file = path.startsWith("scripting::")
      ? path.slice("scripting::".length).replaceAll("::", "/")
      : "../" + path.replaceAll("::", "/");
    const module = new RustModule(
      path,
      this.read(path === "army" || path === "scripting::skua" ? file + "/mod" : file),
    );
    this.modules.set(path, module);
    return module;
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
        if (!/^scripting::\w+$/.test(origin))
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
