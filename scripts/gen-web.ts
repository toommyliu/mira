import { readFileSync, writeFileSync } from "node:fs";

import { format } from "oxfmt";

import { RustModule, rustField, split, tokens } from "./rust-wire.ts";

const output = new URL("../packages/web/src/wire.generated.ts", import.meta.url);
const rust = (path: string) => readFileSync(new URL(`../src/${path}.rs`, import.meta.url), "utf8");
const camel = 'rename_all="camelCase"';
const camelFields = 'rename_all_fields="camelCase"';
const strict = "deny_unknown_fields";
type Casing = "lowercase" | "camelCase" | "snake_case";

function rename(variant: string, casing: Casing) {
  switch (casing) {
    case "lowercase":
      return variant.toLowerCase();
    case "camelCase":
      return variant.charAt(0).toLowerCase() + variant.slice(1);
    case "snake_case":
      return variant.replace(/(?!^)[A-Z]/g, "_$&").toLowerCase();
  }
}

export async function generateWeb(read = rust) {
  const modules = new Map<string, RustModule>();
  function module(file: string) {
    const path = file.replace(/\/mod$/, "").replaceAll("/", "::");
    const cached = modules.get(path);
    if (cached) return cached;
    const owner = new RustModule(path, read(file));
    modules.set(path, owner);
    return owner;
  }

  const api = tokens(read("remote/mod"))
    .join("")
    .match(/constAPI:u32=(\d+);/)?.[1];
  if (!api) throw new Error("Missing remote API version");
  const declarations = [`export const API = ${api};`];
  const types = new Map([
    ["String", "string"],
    ["gpui::SharedString", "string"],
    ["uuid::Uuid", "string"],
    ["serde_json::Value", "unknown"],
    ["chrono::NaiveTime", "string"],
    ["bool", "boolean"],
  ]);

  function define(owner: RustModule, name: string, value: string) {
    types.set(owner.resolve(name), name);
    declarations.push(`export type ${name} = ${value};`);
  }

  function resolve(owner: RustModule, type: string, context: string): string {
    if (/^&'\w+ str$/.test(type)) return "string";
    const slice = type.match(/^&'\w+\[(.+)\]$/)?.[1];
    if (slice) return `ReadonlyArray<${resolve(owner, slice, context)}>`;
    const container = type.match(/^(Vec|Option)<(.+)>$/);
    if (container?.[1] && container[2] && owner.resolve(container[1]) === container[1]) {
      const item = resolve(owner, container[2], context);
      return container[1] === "Vec" ? `ReadonlyArray<${item}>` : `${item} | null`;
    }
    if (type === "[u32;2]") return "readonly [number, number]";
    const date = type.match(/^([\w:]+)<([\w:]+)>$/);
    if (
      date?.[1] &&
      date[2] &&
      owner.resolve(date[1]) === "chrono::DateTime" &&
      owner.resolve(date[2]) === "chrono::Utc"
    )
      return "string";
    let path = owner.resolve(type.replace(/^&'\w+ /, "").replace(/<'\w+>$/, ""), context);
    if (/^(?:[iu](?:8|16|32|64|128|size)|f32|f64)$/.test(path)) return "number";
    const exported = path.match(/^(scripting|schedules|script_inputs)::(\w+)$/);
    if (exported?.[1] && exported[2]) path = module(exported[1] + "/mod").resolve(exported[2]);
    const known = types.get(path);
    if (!known) throw new Error(`Unsupported type ${path} in ${context}`);
    return known;
  }

  function fields(
    owner: RustModule,
    name: string,
    members: string[],
    camelCase: boolean,
    request: boolean,
  ) {
    const parts: string[] = [];
    const flattened: string[] = [];
    for (const member of members) {
      const { key, type, rule } = rustField(member, name, camelCase);
      if (rule === "skip") continue;
      const context = `${name}.${key}`;
      if (rule === "flatten") {
        flattened.push(resolve(owner, type, context));
        continue;
      }
      const option = type.match(/^Option<(.+)>$/)?.[1];
      let optional = request && option !== undefined;
      let value = resolve(owner, type, context);
      if (request) {
        if (rule === "default" || rule === 'default,skip_serializing_if="std::ops::Not::not"')
          optional = true;
        else if (rule === 'deserialize_with="Deserialize::deserialize"') optional = false;
        else if (rule) throw new Error(`Unsupported serde rule in ${context}: ${rule}`);
      } else if (rule) {
        optional = true;
        if (rule === 'skip_serializing_if="Option::is_none"' && option)
          value = resolve(owner, option, context);
        else if (rule === 'skip_serializing_if="is_false"' && type === "bool") value = "true";
        else if (
          !(rule === 'skip_serializing_if="is_one"' && type === "u32") &&
          !(rule === 'skip_serializing_if="<[_]>::is_empty"' && type.startsWith("Vec<"))
        )
          throw new Error(`Unsupported serde rule in ${context}: ${rule}`);
      }
      parts.push(`readonly ${key}${optional ? "?" : ""}: ${value}`);
    }
    return [`{ ${parts.join("; ")} }`, ...flattened].join(" & ");
  }

  function structure(owner: RustModule, name: string, rules: string[] = [], request = false) {
    const members = owner.members("struct", name, rules);
    define(owner, name, fields(owner, name, members, rules.includes(camel), request));
  }

  function literals(owner: RustModule, name: string, casing: Casing) {
    const variants = owner.members("enum", name, [`rename_all="${casing}"`]);
    const values = variants.map((member) => {
      const variant = member.replace(/^#\[default\]/, "");
      if (!/^[A-Z]\w*$/.test(variant)) throw new Error(`Unsupported ${name}::${variant}`);
      return JSON.stringify(rename(variant, casing));
    });
    define(owner, name, values.join(" | "));
  }

  function variants(
    owner: RustModule,
    name: string,
    tag: string | null,
    rules: string[],
    request = false,
  ) {
    const groups = new Map<string, string[]>();
    const members = owner.members("enum", name, [tag ? `tag="${tag}"` : "untagged", ...rules]);
    for (const member of members) {
      const match = member.match(/^(?:#\[default\])?([A-Z]\w*)(?:\{(.+)\}|\((\w+)\))?$/);
      if (!match?.[1]) throw new Error(`Unsupported ${name} variant: ${member}`);
      const [, variant, body, payload] = match;
      const context = `${name}::${variant}`;
      const value = body
        ? fields(owner, context, split(tokens(body), context), rules.includes(camelFields), request)
        : payload
          ? resolve(owner, payload, context)
          : "";
      const tags = groups.get(value) ?? [];
      tags.push(
        JSON.stringify(rename(variant, rules.includes(camel) ? "camelCase" : "snake_case")),
      );
      groups.set(value, tags);
    }
    const choices = Array.from(groups, ([value, tags]) =>
      tag ? [`{readonly ${tag}: ${tags.join(" | ")}}`, value].filter(Boolean).join(" & ") : value,
    );
    define(owner, name, choices.join(" | "));
  }

  function newtype(owner: RustModule, name: string, rules: string[] = []) {
    const members = owner.members("newtype", name, rules);
    if (members.length !== 1 || !members[0]) throw new Error(`Unsupported ${name}`);
    define(owner, name, resolve(owner, members[0].replace(/^pub\(crate\)/, ""), name));
  }

  const tabs = module("remote/tabs");
  const commands = module("remote/commands");
  const catalog = module("remote/catalog");
  const server = module("remote/server");
  const setups = module("accounts/setups");
  const presence = module("tabs/presence");
  const dialog = module("scripting/dialog");
  const schedule = module("schedules/schedule");
  const inputs = module("script_inputs/definition");
  if (
    !tokens(read("script_inputs/definition")).join("").includes("typeValues=Map<String,Json>;") ||
    inputs.resolve("Map") !== "serde_json::Map" ||
    inputs.resolve("Json") !== "serde_json::Value"
  )
    throw new Error("Unsupported script input values");
  define(inputs, "Values", "Readonly<Record<string, unknown>>");
  newtype(module("accounts/mod"), "AccountId", ['from="String"']);
  newtype(setups, "SetupId", ["transparent"]);
  newtype(module("tabs/queue"), "QueuedJobId");
  newtype(dialog, "DialogId");
  variants(dialog, "Request", "op", [camel, camelFields, strict]);
  const days = schedule.members("newtype", "Days", [
    'try_from="Vec<Weekday>"',
    'into="Vec<Weekday>"',
  ]);
  if (days.join() !== "WeekdaySet" || schedule.resolve("Weekday") !== "chrono::Weekday")
    throw new Error("Unsupported schedule days");
  define(schedule, "Days", 'ReadonlyArray<"Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun">');
  structure(schedule, "ScheduleTrigger", [camel]);
  literals(module("fleet/run"), "RunEffect", "camelCase");
  literals(module("fleet/run"), "Same", "camelCase");
  structure(module("fleet/run"), "RunTarget", [camel, strict], true);
  literals(presence, "Standing", "camelCase");
  structure(presence, "Place");
  structure(presence, "Character");
  for (const name of ["PresenceName", "LoginState", "Phase"]) literals(tabs, name, "camelCase");
  literals(tabs, "TabAction", "snake_case");
  variants(tabs, "Blocker", "kind", [camel, camelFields]);
  variants(tabs, "Next", "kind", [camel]);
  variants(tabs, "Time", "kind", [camel]);
  structure(tabs, "QueuedJob", [camel]);
  for (const name of ["Queue", "TabScript", "LastRun", "Plan"]) structure(tabs, name);
  for (const name of ["Row", "AccountRow", "SetupStep", "LaunchOptions", "SetupRow"])
    structure(tabs, name, [camel]);
  for (const name of ["FleetClock", "Head", "Fleet"]) structure(tabs, name, [camel]);
  literals(tabs, "ServerState", "lowercase");
  structure(tabs, "Server", [camel]);
  structure(tabs, "Servers", [camel]);
  literals(module("scripting/runtime"), "Level", "lowercase");
  structure(server, "LineJson");
  structure(server, "Repeat");
  for (const name of ["Hello", "LogEvent", "Closed"]) structure(server, name, [camel]);
  for (const name of ["Paired", "Problem", "Conflicting", "ScheduleConflict", "Answered"])
    structure(server, name);
  structure(commands, "Created", [camel]);
  structure(module("fleet/commands"), "PresetSummary");
  literals(catalog, "SourceType", "lowercase");
  literals(catalog, "ScriptKind", "lowercase");
  variants(inputs, "InputKind", "kind", [camel]);
  structure(inputs, "InputField");
  structure(module("script_inputs/mod"), "Preset");
  for (const name of ["Source", "Entry", "Library", "ScriptPresets", "RunPreset", "ScriptInputs"])
    structure(catalog, name);

  structure(server, "Pairing", [], true);
  structure(server, "Follow", [camel, strict], true);
  structure(setups, "Launch", [camel, strict], true);
  literals(module("remote/setups"), "Conflicts", "lowercase");
  variants(commands, "Target", null, [camelFields, strict], true);
  variants(commands, "Inputs", "kind", [camel, strict], true);
  variants(commands, "Answer", "kind", [camel, strict], true);
  for (const name of ["Script", "StepDraft", "Draft"])
    structure(commands, name, [camel, strict], true);
  variants(commands, "Action", "type", ['rename_all="snake_case"', camelFields, strict], true);
  structure(commands, "Command", [], true);
  structure(commands, "Bulk", [strict], true);

  const { code, errors } = await format(output.pathname, declarations.join("\n"));
  if (errors.length) throw new Error(errors.map((e) => e.message).join("\n"));
  return code;
}

if (import.meta.main) writeFileSync(output, await generateWeb());
