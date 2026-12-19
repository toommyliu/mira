import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const PROD = [
  "accounts -> domain",
  "accounts -> setups",
  "army -> domain",
  "army -> scripting",
  "automation -> bridge",
  "automation -> domain",
  "automation -> scripting",
  "bridge -> army",
  "bridge -> domain",
  "characters -> accounts",
  "characters -> automation",
  "characters -> domain",
  "combat_profiles -> characters",
  "combat_profiles -> domain",
  "core_bots -> accounts",
  "domain -> bridge",
  "packages -> script_inputs",
  "packages -> scripting",
  "packages -> settings",
  "packages -> updates",
  "quit -> settings",
  "remote -> accounts",
  "remote -> packages",
  "remote -> ruffle_view",
  "remote -> schedules",
  "remote -> script_inputs",
  "remote -> scripting",
  "remote -> settings",
  "remote -> setups",
  "ruffle -> army",
  "ruffle -> automation",
  "ruffle -> bridge",
  "ruffle -> domain",
  "ruffle -> scripting",
  "ruffle -> settings",
  "ruffle_view -> accounts",
  "ruffle_view -> army",
  "ruffle_view -> automation",
  "ruffle_view -> bridge",
  "ruffle_view -> characters",
  "ruffle_view -> combat_profiles",
  "ruffle_view -> core_bots",
  "ruffle_view -> domain",
  "ruffle_view -> packages",
  "ruffle_view -> quit",
  "ruffle_view -> ruffle",
  "ruffle_view -> schedules",
  "ruffle_view -> script_inputs",
  "ruffle_view -> scripting",
  "ruffle_view -> settings",
  "ruffle_view -> setups",
  "ruffle_view -> shortcuts",
  "ruffle_view -> updates",
  "schedules -> accounts",
  "schedules -> ruffle_view",
  "schedules -> script_inputs",
  "schedules -> scripting",
  "schedules -> setups",
  "script_inputs -> packages",
  "script_inputs -> scripting",
  "scripting -> army",
  "scripting -> automation",
  "scripting -> bridge",
  "scripting -> domain",
  "scripting -> packages",
  "settings -> packages",
  "settings -> quit",
  "settings -> remote",
  "settings -> ruffle",
  "settings -> ruffle_view",
  "settings -> shortcuts",
  "settings -> updates",
  "setups -> accounts",
  "shortcuts -> ruffle_view",
  "shortcuts -> settings",
  "updates -> packages",
  "updates -> ruffle_view",
  "updates -> scripting",
  "updates -> settings",
];
const TEST_ONLY = [
  "automation -> characters",
  "bridge -> automation",
  "characters -> scripting",
  "domain -> automation",
  "ruffle_view -> remote",
];
const HEADLESS = new Set(["bridge", "domain", "automation", "army", "scripting", "ruffle"]);

function tokenize(source: string): string[] {
  const tokens: string[] = [];
  const lex =
    /\/\/[^\n]*|\/\*|[bc]?r(#*)"|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:x\w\w|u\{[\da-f_]+\}|.)|[^'\\\n])'|(?:r#)?\w+|::|\S/gu;
  for (let match; (match = lex.exec(source));) {
    const token = match[0];
    if (token === "/*") {
      const comment = /\/\*|\*\//g;
      comment.lastIndex = lex.lastIndex;
      let depth = 1;
      while (depth) {
        const delimiter = comment.exec(source);
        assert.ok(delimiter, "unterminated block comment");
        depth += delimiter[0] === "/*" ? 1 : -1;
      }
      lex.lastIndex = comment.lastIndex;
    } else if (match[1] !== undefined) {
      const end = '"' + match[1];
      const index = source.indexOf(end, lex.lastIndex);
      assert.notEqual(index, -1, "unterminated raw string");
      lex.lastIndex = index + end.length;
    } else if (!token.startsWith("//") && !token.includes('"') && !token.includes("'")) {
      tokens.push(token.replace(/^r#/, ""));
    }
  }
  return tokens;
}

type Reference = { from: string; path: string[]; test: boolean };
type Module = { path: string[]; test: boolean; visible: boolean };

function resolve(scope: string[], path: string[]): string[] {
  if (path[0] === "crate") return path.slice(1);
  if (path[0] === "self") return scope.concat(path.slice(1));
  if (path[0] === "super") {
    let levels = 1;
    while (path[levels] === "super") levels++;
    return scope.slice(0, -levels).concat(path.slice(levels));
  }
  return path;
}

function parse(source: string, scope: string[]) {
  const tokens = tokenize(source);
  const modules: Module[] = [];
  const references: Reference[] = [];
  let i = 0;

  function take(token: string) {
    if (tokens[i] !== token) return false;
    i++;
    return true;
  }

  function path(prefix: string[]): string[] {
    const parts = [...prefix];
    take("::");
    while (tokens[i] && /^[\w*]+$/.test(tokens[i]!)) {
      parts.push(tokens[i++]!);
      if (!take("::")) break;
    }
    return parts;
  }

  function reference(scope: string[], parts: string[], test: boolean) {
    const root = parts[0]!;
    if (
      !scope.length ||
      ["crate", "super", "self", "gpui", "mira_ui", "app", "windows"].includes(root)
    ) {
      references.push({ from: scope[0] ?? "main", path: resolve(scope, parts), test });
    }
  }

  function imports(prefix: string[], scope: string[], test: boolean) {
    const parts = path(prefix);
    if (take("{")) {
      while (!take("}")) {
        imports(parts, scope, test);
        if (!take(",")) {
          assert.ok(take("}"));
          break;
        }
      }
    } else {
      if (parts.at(-1) === "self" && parts.length > 1) parts.pop();
      reference(scope, parts, test);
      if (take("as")) i++;
    }
  }

  function scan(scope: string[], inherited: boolean, end?: string) {
    let test = inherited;
    while (i < tokens.length) {
      if (end && take(end)) return;
      if (take("#")) {
        const inner = take("!");
        if (!take("[")) continue;
        const attr = tokens.slice(i, tokens.indexOf("]", i)).join("");
        if (
          attr === "cfg(test)" ||
          attr === "test" ||
          attr === "gpui::test" ||
          attr === "tokio::test" ||
          attr.startsWith("tokio::test(")
        ) {
          test = true;
          if (inner) inherited = true;
        }
        scan(scope, test, "]");
      } else if (tokens[i] === "use" && tokens[i + 1] !== "<") {
        i++;
        imports([], scope, test);
      } else if (take("mod")) {
        const visible = tokens[i - 2] === "pub" || tokens[i - 2] === ")";
        const path = [...scope, tokens[i++]!];
        modules.push({ path, test, visible });
        if (take("{")) scan(path, test, "}");
        test = inherited;
      } else if (take("{")) {
        scan(scope, test, "}");
        test = inherited;
      } else if (take("(")) {
        scan(scope, test, ")");
      } else if (take("[")) {
        scan(scope, test, "]");
      } else if (take(";")) {
        test = inherited;
      } else if (tokens[i + 1] === "::" && /^\w+$/.test(tokens[i]!)) {
        reference(scope, path([]), test);
      } else {
        i++;
      }
    }
  }

  scan(scope, false);
  return { modules, references };
}

type Graph = Map<string, Set<string>>;

function analyze(files: Record<string, string>) {
  const production: Graph = new Map();
  const inclusive: Graph = new Map();
  const violations: string[] = [];
  const testModules = new Set<string>();
  const parsed = Object.entries(files).map(([file, source]) => {
    const scope = file === "main.rs" ? [] : file.replace(/(\/mod)?\.rs$/, "").split("/");
    const { modules, references } = parse(source, scope);
    for (const { path, test, visible } of modules) {
      if (path.length === 1) {
        production.set(path[0]!, new Set());
        inclusive.set(path[0]!, new Set());
      }
      if (test) testModules.add(path.join("/"));
      if (visible && path.join("/") === "bridge/generated")
        violations.push(file + " exposes bridge::generated");
    }
    return { file, scope, references };
  });
  production.set("main", new Set());
  inclusive.set("main", new Set());
  for (const { file, scope, references } of parsed) {
    const fileModule = scope[0] ?? "main";
    assert.ok(production.has(fileModule), "Undeclared top-level module for " + file);
    const testFile = scope.some((_, i) => testModules.has(scope.slice(0, i + 1).join("/")));
    for (const {
      from,
      path: [to],
      test,
    } of references) {
      if (!to || to === from) continue;
      const prod = !testFile && !test;
      if (
        (to === "windows" && from !== "app") ||
        (to === "app" && from !== "main") ||
        ((to === "gpui" || to === "mira_ui") && prod && HEADLESS.has(from))
      ) {
        violations.push(file + " imports " + to);
      }
      if (!inclusive.has(to)) continue;
      inclusive.get(from)!.add(to);
      if (prod) production.get(from)!.add(to);
    }
  }
  return { production, inclusive, violations };
}

function cyclicEdges(graph: Graph) {
  const index = new Map<string, number>();
  const low = new Map<string, number>();
  const stack: string[] = [];
  const active = new Set<string>();
  const edges: string[] = [];

  function visit(node: string) {
    low.set(node, index.size);
    index.set(node, index.size);
    stack.push(node);
    active.add(node);
    for (const next of graph.get(node)!) {
      if (!index.has(next)) {
        visit(next);
        low.set(node, Math.min(low.get(node)!, low.get(next)!));
      } else if (active.has(next)) {
        low.set(node, Math.min(low.get(node)!, index.get(next)!));
      }
    }
    if (low.get(node) !== index.get(node)) return;
    const component = new Set<string>();
    while (!component.has(node)) {
      const member = stack.pop()!;
      active.delete(member);
      component.add(member);
    }
    if (component.size < 2) return;
    for (const from of component) {
      for (const to of graph.get(from)!) {
        if (component.has(to)) edges.push(from + " -> " + to);
      }
    }
  }

  for (const node of graph.keys()) if (!index.has(node)) visit(node);
  return edges.sort();
}

function cycles({ production, inclusive }: ReturnType<typeof analyze>) {
  const prod = cyclicEdges(production);
  return { prod, testOnly: cyclicEdges(inclusive).filter((edge) => !prod.includes(edge)) };
}

test("src respects layer boundaries and introduces no new cycles", () => {
  const root = new URL("../src/", import.meta.url);
  const files = readdirSync(root, { recursive: true, encoding: "utf8" }).filter((file) =>
    file.endsWith(".rs"),
  );
  const result = analyze(
    Object.fromEntries(files.map((file) => [file, readFileSync(new URL(file, root), "utf8")])),
  );
  assert.deepEqual(result.violations, []);
  assert.deepEqual(cycles(result), { prod: PROD, testOnly: TEST_ONLY });
});

test("grouped imports expand nested paths, aliases and relative roots", () => {
  const { references } = parse(
    `
    pub(crate) use crate::{
      alpha, beta::{self, gamma::{Item, Other as Alias}},
    };
    use self::child;
    use super::parent::Item;
    mod inner { use super::super::super::other; }
    fn call() { crate::delta::run(); }
  `,
    ["outer", "nested"],
  );
  assert.deepEqual(
    references.map(({ path }) => path.join("::")),
    [
      "alpha",
      "beta",
      "beta::gamma::Item",
      "beta::gamma::Other",
      "outer::nested::child",
      "outer::parent::Item",
      "other",
      "delta::run",
    ],
  );
});

test("Rust comments and literals cannot create imports or hide real paths", () => {
  const { references } = parse(
    String.raw`
    // use crate::fake;
    /* /* nested */ crate::fake::call(); */
    let text = "quote \" // use crate::fake;";
    let bytes = b"crate::fake::call()";
    let raw = r##" "# use crate::fake; /* "##;
    let raw_bytes = br"crate::fake::call()";
    let chars = ('"', b'}', '\'', '/');
    fn call<'a>(value: &'a crate::real::Item) {}
  `,
    ["outer"],
  );
  assert.deepEqual(references, [{ from: "outer", path: ["real", "Item"], test: false }]);
});

test("test items and external modules stay out of the production graph", () => {
  const result = analyze({
    "main.rs": "mod a; mod b; mod c; mod d; mod e; mod f; #[cfg(test)] mod helpers;",
    "a/mod.rs": `
      #[cfg(test)] mod inline { fn call() { crate::b::run(); } }
      #[cfg(test)] pub(crate) use crate::c::{self, Thing};
      #[cfg(test)] #[allow(dead_code)] fn check(_: crate::d::Item) {}
      #[cfg(test)] pub(super) mod fixtures;
      #[cfg(test)] mod tests;
      use crate::f;
    `,
    "a/fixtures.rs": "use super::super::e;",
    "a/tests.rs": "mod more; use crate::helpers;",
    "a/tests/more.rs": "use crate::d;",
    "helpers.rs": "use crate::a;",
  });
  assert.deepEqual([...result.production.get("a")!], ["f"]);
  assert.deepEqual([...result.inclusive.get("a")!].sort(), ["b", "c", "d", "e", "f", "helpers"]);
  assert.equal(result.production.get("helpers")!.size, 0);
  assert.deepEqual([...result.inclusive.get("helpers")!], ["a"]);
});

test("cycles include every internal edge across production and test graphs", () => {
  const result = analyze({
    "main.rs": "mod a { use crate::b; } mod b; mod c; mod d;",
    "b.rs": "use crate::a; #[tokio::test] async fn check() { crate::c::call(); }",
    "c.rs": "use crate::d; #[cfg(test)] use crate::a;",
    "d.rs": "use crate::c;",
  });
  assert.deepEqual(cycles(result), {
    prod: ["a -> b", "b -> a", "c -> d", "d -> c"],
    testOnly: ["b -> c", "c -> a"],
  });
});

test("only main imports app and only app imports windows, including inline modules and tests", () => {
  const result = analyze({
    "main.rs": "mod a; mod windows; mod app { use crate::windows; } fn main() { app::run(); }",
    "a.rs": "#[cfg(test)] mod tests { use crate::{app, windows::Thing}; }",
  });
  assert.deepEqual(result.violations, ["a.rs imports app", "a.rs imports windows"]);
});

test("headless production code cannot use gpui or mira_ui", () => {
  for (const name of HEADLESS) {
    const file = name + ".rs";
    const result = analyze({
      "main.rs": "mod " + name + ";",
      [file]: `
        use gpui as ui;
        use mira_ui::Theme;
        fn run(_: &gpui::App) {}
        #[cfg(test)] mod tests { use gpui::App; use mira_ui::Theme; }
      `,
    });
    assert.deepEqual(result.violations, [
      file + " imports gpui",
      file + " imports mira_ui",
      file + " imports gpui",
    ]);
  }
});

test("generated bindings stay private to bridge", () => {
  for (const visibility of ["pub", "pub(crate)"]) {
    const result = analyze({
      "main.rs": "mod bridge;",
      "bridge/mod.rs": visibility + " mod generated;",
    });
    assert.deepEqual(result.violations, ["bridge/mod.rs exposes bridge::generated"]);
  }
});
