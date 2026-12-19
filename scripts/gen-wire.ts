import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { parseArgs } from "node:util";

import { format } from "oxfmt";

const output = new URL("../packages/mira/src/wire.generated.ts", import.meta.url);
const rust = (module: string) =>
  readFileSync(new URL(`../src/scripting/${module}.rs`, import.meta.url), "utf8");

const types = new Map([
  ["ItemQuery", "ItemQuery"],
  ["Pool", "InventoryPool"],
  ["Slot", "EnhancementSlot"],
  ["String", "string"],
  ["i32", "number"],
  ["bool", "boolean"],
]);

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

export function serdeVariants(source: string, name: string, expected: readonly string[]): string[] {
  const input = tokens(source);
  let start = -1;
  let depth = 0;
  for (const [i, token] of input.entries()) {
    if (token === "{") depth++;
    else if (token === "}") depth--;
    else if (depth === 0 && token === "enum" && input[i + 1] === name) {
      if (start !== -1) throw new Error(`Multiple top-level enums named ${name}`);
      start = i;
    }
  }
  if (start === -1) throw new Error(`Missing top-level enum ${name}`);
  const previous = Math.max(input.lastIndexOf(";", start), input.lastIndexOf("}", start));
  const header = input
    .slice(previous + 1, start)
    .join("")
    .replace(/#\[derive\([^)]*\)\]/g, "");
  const serde = header.match(/^#\[serde\(([^)]*)\)\](?:pub(?:\(crate\))?)?$/)?.[1];
  if (
    input[start + 2] !== "{" ||
    serde?.split(",").filter(Boolean).sort().join() !== expected.toSorted().join()
  ) {
    throw new Error(`Missing or unsupported serde declaration for ${name}`);
  }

  const variants: string[] = [];
  let from = start + 3;
  depth = 0;
  for (let i = from; i < input.length; i++) {
    const token = input[i];
    if (depth === 0 && (token === "," || token === "}")) {
      if (from < i) variants.push(input.slice(from, i).join(""));
      if (token === "}") return variants;
      from = i + 1;
    } else if (token === "{") depth++;
    else if (token === "}") depth--;
  }
  throw new Error(`Unterminated enum ${name}`);
}

const camelCase = (variant: string) => variant.charAt(0).toLowerCase() + variant.slice(1);

export function requestTuples(source: string, name: string, imports = new Set<string>()): string[] {
  const variants = serdeVariants(source, name, [
    'tag="op"',
    'rename_all="camelCase"',
    'rename_all_fields="camelCase"',
    "deny_unknown_fields",
  ]);
  return variants.map((variant) => {
    const match = variant.match(/^([A-Z]\w*)(?:\{([^{}]*)\})?$/);
    if (!match?.[1]) throw new Error(`Unsupported variant ${name}::${variant}`);
    const op = `op: "${camelCase(match[1])}"`;
    if (!match[2]) return `[${op}]`;
    let optional = true;
    const fields = match[2]
      .split(",")
      .filter(Boolean)
      .map((field) => {
        const parts = field.match(/^([a-z][a-z0-9]*(?:_[a-z0-9]+)*):(?:Option<(\w+)>|(\w+))$/);
        const type = types.get(parts?.[2] ?? parts?.[3] ?? "");
        if (!parts?.[1] || !type) throw new Error(`Unsupported field in ${name}::${variant}`);
        if (/^[A-Z]/.test(type)) imports.add(type);
        const key = parts[1].replace(/_(\w)/g, (_, c: string) => c.toUpperCase());
        if (parts[2]) return `${key}?: ${type} | null | undefined`;
        optional = false;
        return `${key}: ${type}`;
      });
    return `[${op}, args${optional ? "?" : ""}: { ${fields.join("; ")} }]`;
  });
}

export async function generateWire(): Promise<string> {
  const calls = serdeVariants(rust("calls"), "ScriptRequest", [
    'tag="domain"',
    'rename_all="camelCase"',
  ]);
  const imports = new Set<string>();
  const domains = ["Inventory", "TempInventory", "Bank", "House"].map((name) => {
    const call = calls.find((variant) => variant.startsWith(`${name}(`));
    const path = call?.match(/\((\w+)::(\w+)\)$/);
    if (!path?.[1] || !path[2]) throw new Error(`Missing or unsupported ScriptRequest::${name}`);
    const requests = requestTuples(rust(path[1]), path[2], imports);
    return `${camelCase(name)}: ${requests.join(" | ")};`;
  });
  const header = imports.size
    ? `import type { ${[...imports].sort().join(", ")} } from "./mira.ts";`
    : "";
  const source = `${header}

export type WireArgs = {
${domains.join("\n")}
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
