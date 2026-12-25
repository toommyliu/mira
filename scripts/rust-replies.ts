import { RustModule, split, tokens } from "./rust-wire.ts";

type Group = { open: string; body: string[] };
type Token = string | Group;

const closing = new Map([
  ["(", ")"],
  ["{", "}"],
  ["[", "]"],
]);

function group(input: string[], index: number, context: string) {
  const open = input[index]!;
  const end = closing.get(open);
  let depth = 1;
  for (let i = index + 1; i < input.length; i++) {
    if (input[i] === open) depth++;
    if (input[i] === end && --depth === 0) return { open, body: input.slice(index + 1, i) };
  }
  throw new Error(`Unclosed ${open} in ${context}`);
}

function outer(input: string[], context: string) {
  const result: Token[] = [];
  for (let i = 0; i < input.length; i++) {
    const token = input[i]!;
    if (!closing.has(token)) result.push(token);
    else {
      const nested = group(input, i, context);
      result.push(nested);
      i += nested.body.length + 1;
    }
  }
  return result;
}

const isGroup = (token: Token | undefined, open: string): token is Group =>
  typeof token === "object" && token.open === open;

function replyType(expression: Token[], context: string) {
  const [name, bang, args] = expression;
  if (expression.length === 3 && name === "reply" && bang === "!" && isGroup(args, "(")) {
    let depth = 0;
    for (const [i, token] of args.body.entries()) {
      if (token === "<") depth++;
      else if (token === ">") depth--;
      else if (token === "," && !depth && i > 0 && i + 1 < args.body.length)
        return args.body.slice(0, i).join("");
    }
  }
  throw new Error(`Expected a typed reply! in ${context}`);
}

// Each success must be the handler's final reply! or a complete match arm.
// Only errors may return early, so an untyped success can't hide in a branch.
function handler(module: RustModule, name: string, operations: string[]) {
  const context = `${module.path}::${name}`;
  const method =
    module.path === "scripting::dialog"
      ? /^answer$/
      : module.path === "scripting::fs"
        ? /^perform$/
        : /^serve(?:_\w+)?$/;
  const input = module.handler(name, method);
  for (const [i, token] of input.entries()) {
    if (token !== "return") continue;
    if (input[i + 1] === "Err" && input[i + 2] === "(") {
      const end = i + 4 + group(input, i + 2, context).body.length;
      if (input[end] === ";" || input[end] === ",") continue;
    }
    throw new Error(`Early return can bypass typed replies in ${context}`);
  }

  const body = outer(input, context);
  let tail = body.slice(body.lastIndexOf(";") + 1);
  if (tail.length === 2 && tail[0] === "Ok" && isGroup(tail[1], "("))
    tail = outer(tail[1].body, context);
  if (tail[0] === "reply") {
    const type = replyType(tail, context);
    return operations.map(() => type);
  }
  if (tail.length !== 3 || tail[0] !== "match" || tail[1] !== "request" || !isGroup(tail[2], "{"))
    throw new Error(`Expected a reply match in ${context}`);

  const arms = outer(tail[2].body, context);
  const types = new Map<string, string>();
  for (let i = 0; i < arms.length;) {
    const variant = arms[i + 2];
    if (arms[i] !== name || arms[i + 1] !== "::" || typeof variant !== "string")
      throw new Error(`Unsupported reply arm in ${context}`);
    const op = variant.charAt(0).toLowerCase() + variant.slice(1);
    if (!operations.includes(op) || types.has(op))
      throw new Error(`Unexpected reply ${context}::${variant}`);
    i += 3;
    if (isGroup(arms[i], "{") || isGroup(arms[i], "(")) i++;
    if (arms[i++] !== "=" || arms[i++] !== ">")
      throw new Error(`Unsupported pattern in ${context}::${variant}`);
    const block = arms[i];
    const expression = isGroup(block, "{") ? outer(block.body, context) : arms.slice(i, i + 3);
    types.set(op, replyType(expression, `${context}::${variant}`));
    i += isGroup(block, "{") ? 1 : 3;
    if (arms[i] === ",") i++;
  }
  return operations.map((op) => {
    const type = types.get(op);
    if (!type) throw new Error(`Missing reply for ${context}.${op}`);
    return type;
  });
}

type Output = { type: string; keys?: readonly string[] };
type Resolve = (type: string, serializer?: string) => Output;

const records = new Set([
  "ArmyInfo",
  "Server",
  "AutoReloginSettings",
  "GameSettings",
  "State",
  "Position",
  "Faction",
  "Aura",
  "Monster",
  "Drop",
  "RoomPlayer",
  "ItemQuery",
  "ItemPool",
  "Enhancement",
  "DamageTarget",
  "GearBoost",
  "Item",
  "TempItem",
  "QuestStatus",
  "ItemCount",
  "QuestReward",
  "Quest",
  "DropConfig",
  "QuestConfig",
  "BoostConfig",
  "ShopItem",
  "Shop",
  "RenderingMode",
  "WatchdogAction",
  "Rooms",
]);

const aliases = new Map([
  ["domain::combat::CombatTarget", "Sdk.Target"],
  ["domain::quests::Cadence", "Sdk.QuestCadence"],
  ["domain::quests::RewardKind", "Sdk.QuestRewardKind"],
  ["automation::quests::Registered", "Sdk.RegisteredQuest"],
  ["automation::scripts::Settings", "Sdk.ScriptOptions"],
  ["automation::watchdog::Rule", "Sdk.WatchdogRule"],
  ["domain::roster::ListedPlayer", "Sdk.SessionStatus"],
  ["domain::roster::PlayerPlace", "Sdk.SessionPlace"],
  ["scripting::fs::Entry", 'import("./fs.ts").Entry'],
  ["scripting::http::Response", 'Omit<import("./http.ts").Response, "ok">'],
]);

const visibility = /^(?:pub |pub\((?:crate|super)\))/;

function object(fields: string[], camel: boolean, resolve: Resolve, context: string): Output {
  const keys = new Set<string>();
  const parts: string[] = [];
  const flattened: string[] = [];
  function add(key: string) {
    if (keys.has(key)) throw new Error(`Duplicate reply field ${context}.${key}`);
    keys.add(key);
  }
  for (const field of fields) {
    const attribute = field.match(/^#\[serde\(([^)]*)\)\]/);
    const rule = attribute?.[1];
    if (rule === "skip" || rule === "skip_serializing") continue;
    const raw = field.slice(attribute?.[0].length ?? 0).replace(visibility, "");
    const match = raw.match(/^([a-z][a-z0-9]*(?:_[a-z0-9]+)*):(.+)$/);
    if (!match?.[1] || !match[2]) throw new Error(`Unsupported reply field ${context}.${field}`);
    const [, name, type] = match;
    const serializer = rule?.match(/^serialize_with="(\w+::\w+)"$/)?.[1];
    const value = resolve(type, serializer);
    if (rule === "flatten") {
      if (value.type === "null") continue;
      if (!value.keys) throw new Error(`Unsupported flatten in ${context}.${field}`);
      value.keys.forEach(add);
      flattened.push(`(${value.type})`);
      continue;
    }
    const rename = rule?.match(/^rename="([A-Za-z_]\w*)"$/)?.[1];
    if (rule && !rename && !serializer && rule !== "default")
      throw new Error(`Unsupported reply serde rule in ${context}.${field}`);
    const key =
      rename ?? (camel ? name.replace(/_(\w)/g, (_, c: string) => c.toUpperCase()) : name);
    add(key);
    parts.push(`readonly ${key}: ${value.type}`);
  }
  if (parts.length) flattened.unshift(`{ ${parts.join("; ")} }`);
  if (!flattened.length) throw new Error(`Empty reply object in ${context}`);
  return { type: flattened.join(" & "), keys: [...keys] };
}

function enumeration(
  members: string[],
  rules: string[],
  resolve: Resolve,
  context: string,
  rename: (variant: string, casing: string) => string,
): Output {
  const get = (key: string) => rules.find((rule) => rule.startsWith(key + "="))?.split('"')[1];
  const tag = get("tag");
  const casing = get("rename_all");
  const values: string[] = [];
  const units: string[] = [];
  const keys = new Set<string>();
  if (tag) keys.add(tag);
  for (const member of members) {
    const match = member.match(
      /^(?:#\[(default|serde\(untagged\))\])?([A-Z]\w*)(?:\{(.+)\}|\(([^)]+)\))?$/,
    );
    if (!match?.[2]) throw new Error(`Unsupported reply variant ${context}::${member}`);
    const [, attr, name, fields, wrapped] = match;
    const untagged = rules.includes("untagged") || attr === "serde(untagged)";
    const value = JSON.stringify(casing ? rename(name, casing) : name);
    if (!fields && !wrapped && !untagged) {
      units.push(value);
      continue;
    }
    const data = fields
      ? object(
          split(tokens(fields), context),
          get("rename_all_fields") === "camelCase",
          resolve,
          context,
        )
      : wrapped
        ? resolve(wrapped)
        : undefined;
    if (!data || (!untagged && !tag))
      throw new Error(`Unsupported reply variant ${context}::${member}`);
    if (untagged) values.push(data.type);
    else {
      if (!tag || !data.keys || data.keys.includes(tag))
        throw new Error(`Invalid tag in ${context}::${member}`);
      data.keys.forEach((key) => keys.add(key));
      values.push(`{ readonly ${tag}: ${value} } & (${data.type})`);
    }
  }
  if (units.length)
    values.push(tag ? `{ readonly ${tag}: ${units.join(" | ")} }` : units.join(" | "));
  return { type: values.join(" | "), ...(tag && { keys: [...keys] }) };
}

export class Replies {
  readonly checks = new Map<string, string>();
  readonly cache = new Map<string, Output>();
  readonly resolving = new Set<string>();
  readonly module: (path: string) => RustModule;
  readonly rename: (variant: string, casing: string) => string;

  constructor(
    module: (path: string) => RustModule,
    rename: (variant: string, casing: string) => string,
  ) {
    this.module = module;
    this.rename = rename;
  }

  operations(module: RustModule, name: string, operations: string[]) {
    const replies = handler(module, name, operations).map((rust, index) => {
      const op = operations[index]!;
      const context = `${module.path}::${name}.${op}`;
      if (
        rust === "serde_json::Value" &&
        ((module.path === "scripting::flash" && ["get", "getStatic", "call"].includes(op)) ||
          (module.path === "scripting::feeds" && op === "next"))
      )
        return "Sdk.Json";
      if (
        module.path === "scripting::army" &&
        op === "gather" &&
        rust === "Vec<Value>" &&
        module.resolve("Value") === "serde_json::Value"
      )
        return "ReadonlyArray<Sdk.Json>";
      const { type } = this.resolve(module, rust, context);
      if (module.path === "scripting::auth" && op === "connect") {
        this.checks.set("Sdk.ConnectResult", type);
        return "Sdk.ConnectResult";
      }
      return type;
    });
    if (module.path === "scripting::http") return replies[0]!;
    return `{ ${operations.map((op, i) => `${op}: ${replies[i]}`).join("; ")} }`;
  }

  private resolve(
    module: RustModule,
    type: string,
    context: string,
    params = new Map<string, Output>(),
  ): Output {
    const parameter = params.get(type);
    if (parameter) return parameter;
    if (type === "()") return { type: "null" };
    if (type === "&str") return { type: "string" };
    const container = type.match(/^([\w:]+)<(.+)>$/);
    const path = module.resolve(container?.[1] ?? type, context);
    if (path === "scripting::reply::Flag" && /^(true|false)$/.test(container?.[2] ?? "")) {
      const implementation = this.module("scripting::reply").implementation(
        "<const OK: bool> Serialize for Flag<OK>",
      );
      if (
        implementation !==
        "fn serialize<S:Serializer>(&self,serializer:S)->Result<S::Ok,S::Error>{serializer.serialize_bool(OK)}"
      )
        throw new Error(`Unsupported success flag serialization in ${context}`);
      return { type: container![2]! };
    }
    const args = container?.[2]
      ? split(tokens(container[2]), context).map((arg) =>
          this.resolve(module, arg, context, params),
        )
      : [];
    if (args.length === 1 && path === "Option") return { type: `${args[0]!.type} | null` };
    if (args.length === 1 && path === "Vec") return { type: `ReadonlyArray<${args[0]!.type}>` };
    if (path === "std::collections::BTreeMap" && args.length === 2 && args[0]?.type === "string")
      return { type: `Readonly<Record<string, ${args[1]!.type}>>` };
    if (path === "String") return { type: "string" };
    if (path === "bool") return { type: "boolean" };
    if (/^(?:[iu](?:8|16|32|64|size)|f32|f64|serde_json::Number)$/.test(path))
      return { type: "number" };
    if (!/^(?:scripting|domain|army|automation)::/.test(path))
      throw new Error(`Unsupported reply type ${path} in ${context}`);
    return this.named(path, args);
  }

  private named(path: string, args: Output[]): Output {
    const cached = this.cache.get(path);
    if (!args.length && cached) return cached;
    const name = path.slice(path.lastIndexOf("::") + 2);
    const owner = this.module(path.slice(0, path.lastIndexOf("::")));
    if (this.resolving.has(path)) throw new Error(`Cyclic reply type ${path}`);
    this.resolving.add(path);
    const source = owner.resolve(name, path);
    let result =
      source === path ? this.definition(owner, name, args, path) : this.named(source, args);
    const sdk = aliases.get(path) ?? (records.has(name) ? `Sdk.${name}` : undefined);
    if (source === path && sdk) {
      if (this.checks.has(sdk)) throw new Error(`Ambiguous reply record ${sdk} for ${path}`);
      this.checks.set(sdk, result.type);
      result = { ...result, type: sdk };
    }
    this.resolving.delete(path);
    if (!args.length) this.cache.set(path, result);
    return result;
  }

  private definition(owner: RustModule, name: string, args: Output[], path: string): Output {
    const { kind, members, rules, parameters } = owner.serialized(name);
    if (parameters.length !== args.length)
      throw new Error(`Missing reply type arguments for ${path}`);
    const params = new Map(parameters.map((key, i) => [key, args[i]!]));
    const resolve: Resolve = (type, serializer) => {
      if (
        serializer &&
        !(
          path === "domain::world::Monster" &&
          ["MonMapId", "MonsterId"].includes(type) &&
          serializer === `${type}::serialize_number` &&
          owner
            .implementation(type)
            .includes(
              "fn serialize_number<S:Serializer>(&self,serializer:S)->Result<S::Ok,S::Error>{serializer.serialize_f64(f64::from(self.0))}",
            )
        )
      )
        throw new Error(`Unsupported reply serializer ${serializer} in ${path}`);
      return this.resolve(owner, type, path, params);
    };
    for (const rule of rules) {
      if (
        !/^(?:default|deny_unknown_fields|transparent|untagged|tag="\w+"|rename_all="(?:camelCase|lowercase|kebab-case)"|rename_all_fields="camelCase"|(?:from|try_from|into)="\w+")$/.test(
          rule,
        )
      )
        throw new Error(`Unsupported reply serde rule for ${path}: ${rule}`);
    }
    const into = rules.find((rule) => rule.startsWith("into="))?.split('"')[1];
    if (into) return resolve(into);
    if (kind === "newtype" && rules.includes("transparent") && members.length === 1)
      return resolve(members[0]!.replace(visibility, ""));
    if (kind === "enum") return enumeration(members, rules, resolve, path, this.rename);
    if (
      kind === "struct" &&
      rules.every((rule) =>
        ["default", "deny_unknown_fields", 'rename_all="camelCase"'].includes(rule),
      )
    )
      return object(members, rules.includes('rename_all="camelCase"'), resolve, path);
    throw new Error(`Unsupported reply declaration for ${path}`);
  }

  contracts() {
    const settled = this.named("scripting::calls::Settled", [{ type: "A" }]);
    return `export type Settled<A> = ${settled.type};

      type Flat<T> = T extends object ? { [K in keyof T]: T[K] } : T;
      type Matches<SdkType, RustType> = Equals<Flat<SdkType>, Flat<RustType>>;
      type Check<T extends true> = T;
      export type ReplyContracts = [
        ${[...this.checks].map(([sdk, type]) => `Check<Matches<${sdk}, ${type}>>`).join(",\n")}
      ];`;
  }
}
