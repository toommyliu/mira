import { readFileSync, writeFileSync } from "node:fs";

import { format } from "oxfmt";

import { RustModule, rustField } from "./rust-wire.ts";

const output = new URL("../packages/web/test/wire.generated.ts", import.meta.url);
const rust = (path: string) => readFileSync(new URL(`../src/${path}.rs`, import.meta.url), "utf8");

const omissions = new Set([
  'skip_serializing_if="Vec::is_empty"',
  'skip_serializing_if="<[_]>::is_empty"',
  'skip_serializing_if="is_false"',
  'skip_serializing_if="std::ops::Not::not"',
  'skip_serializing_if="is_one"',
  'skip_serializing_if="is_zero"',
]);

export async function generateWeb(read = rust) {
  const types = new Map<string, string>([
    ["String", "string"],
    ["gpui::SharedString", "string"],
    ["bool", "boolean"],
  ]);
  const declarations: string[] = [];
  const module = (path: string) =>
    new RustModule(path.replace(/\/mod$/, "").replaceAll("/", "::"), read(path));
  const tabs = module("remote/tabs");
  const server = module("remote/server");
  const catalog = module("remote/catalog");
  const setups = module("accounts/setups");
  const id = setups.members("newtype", "SetupId", ["transparent"]);
  if (id.length !== 1 || id[0] !== "Uuid" || setups.resolve("Uuid") !== "uuid::Uuid")
    throw new Error("Unsupported SetupId");
  types.set(setups.resolve("SetupId"), "string");

  function define(owner: RustModule, name: string, alias: string, value: string) {
    types.set(owner.resolve(name), alias);
    declarations.push(`export type ${alias} = ${value};`);
  }

  function literals(owner: RustModule, name: string, casing: "lowercase" | "camelCase") {
    const values = owner.members("enum", name, [`rename_all="${casing}"`]).map((variant) => {
      if (!/^[A-Z]\w*$/.test(variant)) throw new Error(`Unsupported ${name}::${variant}`);
      return JSON.stringify(
        casing === "lowercase"
          ? variant.toLowerCase()
          : variant.charAt(0).toLowerCase() + variant.slice(1),
      );
    });
    define(owner, name, name, values.join(" | "));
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
    let path = owner.resolve(type.replace(/<'\w+>$/, ""), context);
    if (/^[iu](?:8|16|32|64|size)$/.test(path)) return "number";
    if (path === "remote::commands::Action") path = module("remote/commands").resolve("Action");
    if (path === "scripting::Level") path = module("scripting/mod").resolve("Level");
    const known = types.get(path);
    if (!known) throw new Error(`Unsupported type ${path} in ${context}`);
    return known;
  }

  function structure(
    owner: RustModule,
    name: string,
    {
      alias = name,
      rules = [],
      request = false,
    }: {
      alias?: string;
      rules?: string[];
      request?: boolean;
    } = {},
  ) {
    const fields = owner.members("struct", name, rules).map((field) => {
      const { key, type, rule } = rustField(field, alias, rules.includes('rename_all="camelCase"'));
      const context = `${alias}.${key}`;
      const option = type.match(/^Option<(.+)>$/)?.[1];
      const skipNone = rule === 'skip_serializing_if="Option::is_none"';
      if (
        rule &&
        (request ||
          (skipNone ? !option || owner.resolve("Option") !== "Option" : !omissions.has(rule)))
      )
        throw new Error(`Unsupported serde rule in ${context}: ${rule}`);
      const optional = rule !== undefined || (request && option !== undefined);
      const value = resolve(owner, skipNone && option ? option : type, context);
      return `readonly ${key}${optional ? "?" : ""}: ${value}`;
    });
    define(owner, name, alias, `{ ${fields.join("; ")} }`);
  }

  literals(module("fleet/commands"), "TabAction", "lowercase");
  literals(tabs, "Phase", "camelCase");
  literals(module("scripting/runtime"), "Level", "lowercase");
  literals(server, "ConflictChoice", "lowercase");
  structure(tabs, "Queue");
  structure(tabs, "Script", { alias: "TabScript" });
  structure(tabs, "Row", { rules: ['rename_all="camelCase"'] });
  structure(module("remote/setups"), "Row", { alias: "Setup" });
  structure(tabs, "Body", { alias: "Snapshot" });
  structure(server, "LineJson", { alias: "Line" });
  structure(server, "LogEvent");
  structure(catalog, "Script");
  structure(catalog, "Body", { alias: "Catalog" });
  structure(server, "Pairing", { request: true });
  structure(server, "Paired");
  structure(server, "Expected", { request: true });
  structure(server, "SetupOrder", { request: true, rules: ["deny_unknown_fields"] });
  structure(server, "Problem");
  structure(server, "Conflicting");

  const { code, errors } = await format(output.pathname, declarations.join("\n"));
  if (errors.length) throw new Error(errors.map((e) => e.message).join("\n"));
  return code;
}

if (import.meta.main) writeFileSync(output, await generateWeb());
