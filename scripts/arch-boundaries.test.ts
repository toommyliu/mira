import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const HEADLESS = new Set([
  "bridge",
  "domain",
  "automation",
  "army",
  "scripting",
  "net",
  "session",
  "lite",
  "ruffle",
  "redact",
]);

const RUFFLE_FREE = new Set(["net", "session", "lite"]);

const TIMER_OWNERS = new Set([
  "automation/anti_afk.rs::clear_afk",
  "automation/auto_attack.rs::run",
  "automation/auto_relogin.rs::recover",
  "automation/auto_relogin.rs::wait_for_stuck_dialog",
  "automation/auto_zone.rs::follow_zones",
  "automation/boosts.rs::run",
  "automation/game_settings.rs::run",
  "automation/quests.rs::run",
  "automation/sign_in.rs::online",
  "automation/spammer.rs::run",
  "automation/watchdog.rs::watch_run",
  "domain/auth.rs::connect_tracked",
  "domain/auth.rs::space_out",
  "domain/auth.rs::wait_out_kick",
  "domain/combat.rs::fight",
  "domain/combat.rs::ready",
  "domain/counter_attack.rs::expire",
  "domain/follow.rs::next",
  "domain/mod.rs::poll",
  "domain/mod.rs::retry_after_combat",
  "domain/mod.rs::settle",
  "domain/player.rs::landed",
  "domain/player.rs::walk_and_arrive",
  "domain/quests.rs::retry",
  "domain/retreat.rs::retreat",
  "lite/client.rs::schedule",
  "scripting/loop_taunt.rs::turn",
  "scripting/skua/compile.rs::finish",
  "scripting/skua/worker.rs::abandon",
  "scripting/skua/worker.rs::listen",
]);

const INSTANT_OWNERS = new Set([
  "remote/mod.rs::expiry_timer",
  "remote/mod.rs::invite_on",
  "remote/mod.rs::waiting",
  "remote/server.rs::events",
  "remote/tabs.rs::mark",
  "remote/tailscale.rs::check",
  "remote/tailscale.rs::settle",
]);

function tokenize(source: string): string[] {
  const tokens: string[] = [];
  const lex =
    /\/\/[^\n]*|\/\*|[bc]?r(#*)"|[bc]?"(?:\\[\s\S]|[^"\\])*"|b?'(?:\\(?:x\w\w|u\{[\da-f_]+\}|.)|[^'\\\n])'|(?:r#)?\w+|::|=>|->|\S/gu;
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
      tokens.push('"' + source.slice(lex.lastIndex, index) + '"');
      lex.lastIndex = index + end.length;
    } else if (token.startsWith('"')) {
      tokens.push(token);
    } else if (!token.startsWith("//") && !token.includes('"') && !token.includes("'")) {
      tokens.push(token.replace(/^r#/, ""));
    }
  }
  return tokens;
}

type Reference = { from: string; path: string[]; test: boolean };
type Module = { path: string[]; test: boolean; visible: boolean };
type PacketImpl = { format: string | undefined; command: string | undefined; test: boolean };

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
  const packets: PacketImpl[] = [];
  const packetAliases: boolean[] = [];
  const sleeps = new Set<string>();
  const instants = new Set<string>();
  const timers = new Set(["sleep", "sleep_until"]);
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
      ["crate", "super", "self", "gpui", "mira_ui", "ruffle_core", "app", "windows"].includes(root)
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
      if (take("as")) {
        const alias = tokens[i++];
        if (alias && parts.at(-1) === "Packet") packetAliases.push(test);
        if (alias && !test && timers.has(parts.at(-1)!)) timers.add(alias);
      }
    }
  }

  function isPacketImpl(start: number): boolean {
    let depth = 0;
    for (let j = start; j < tokens.length; j++) {
      const token = tokens[j]!;
      if (token === "<") depth++;
      else if (token === ">" && depth > 0) depth--;
      else if (depth === 0) {
        if (token === "{" || token === ";") return false;
        if (token === "Packet" && tokens[j + 1] === "for") return true;
      }
    }
    return false;
  }

  type Block = "match" | "packet";
  function scan(scope: string[], inherited: boolean, end?: string, owner = "", block?: Block) {
    let fn = owner;
    let test = inherited;
    let angles = 0;
    let context: "type" | "expression" | "item" = "type";
    let nextBlock: Block | undefined;
    let format: string | undefined;
    let command: string | undefined;
    while (i < tokens.length) {
      if (end && take(end)) break;
      if (test && !inherited && end) {
        const token = tokens[i];
        const prev = tokens[i - 1]!;
        if ((token === "where" || token === "type") && tokens[i + 1] !== ":") context = "item";
        if (!angles && context !== "item" && (token === "if" || token === "=>" || token === "="))
          context = "expression";
        // In an expression, < can compare or shift values. Type arguments use ::<.
        if (token === "<" && (context === "type" || angles || prev === "::")) angles++;
        if (token === ">" && angles) angles--;
        if (token === "|" && ["=>", "=", "move", "async"].includes(prev)) {
          while (take("|")) scan(scope, test, "|", fn);
          if (take("->")) context = "type";
          continue;
        }
        if (token === "," && !angles && context !== "item") test = inherited;
      }
      if (
        block === "packet" &&
        !test &&
        tokens[i] === "const" &&
        (tokens[i + 1] === "FORMAT" || tokens[i + 1] === "CMD")
      ) {
        const declaration = tokens.slice(i, tokens.indexOf(";", i));
        const value = declaration.slice(declaration.indexOf("=") + 1).join("");
        if (tokens[i + 1] === "FORMAT") format = value;
        else command = value;
      }
      if (tokens[i] === "fn" && /^\w+$/.test(tokens[i + 1] ?? "")) fn = tokens[i + 1]!;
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
          angles = 0;
          context = "type";
          test = true;
          if (inner) inherited = true;
        }
        scan(scope, test, "]");
      } else if (tokens[i] === "use" && tokens[i + 1] !== "<") {
        i++;
        imports([], scope, test);
      } else if (take("impl")) {
        nextBlock = isPacketImpl(i) ? "packet" : undefined;
      } else if (take("match")) {
        // A leading block is the value being matched, before the arms.
        if (take("{")) scan(scope, test, "}", fn);
        nextBlock = "match";
      } else if (take("mod")) {
        const visible = tokens[i - 2] === "pub" || tokens[i - 2] === ")";
        const path = [...scope, tokens[i++]!];
        modules.push({ path, test, visible });
        if (take("{")) scan(path, test, "}");
        test = inherited;
        nextBlock = undefined;
      } else if (take("{")) {
        const inType = angles > 0 && ["<", ",", "!"].includes(tokens[i - 2]!);
        scan(scope, test, "}", fn, nextBlock);
        nextBlock = undefined;
        // A type argument or struct pattern can end before the attributed item.
        const pattern = tokens[i] === "=>" || (block === "match" && tokens[i] === "if");
        if (test && !inherited && (inType || pattern)) continue;
        fn = owner;
        test = inherited;
      } else if (take("(")) {
        if (!test && tokens[i - 3] !== "fn" && timers.has(tokens[i - 2]!)) sleeps.add(fn);
        if (!test && tokens[i - 3] === "." && tokens[i - 2] === "now") instants.add(fn);
        scan(scope, test, ")", fn);
      } else if (take("[")) {
        scan(scope, test, "]", fn);
      } else if (take(";")) {
        fn = owner;
        test = inherited;
        nextBlock = undefined;
      } else if (tokens[i + 1] === "::" && /^\w+$/.test(tokens[i]!)) {
        const parts = path([]);
        if (!test && parts.slice(-2).join("::") === "Instant::now") instants.add(fn);
        reference(scope, parts, test);
      } else {
        i++;
      }
    }
    if (block === "packet") {
      packets.push({ format, command, test: inherited });
    }
  }

  scan(scope, false);
  return { modules, references, packets, packetAliases, sleeps, instants };
}

type Graph = Map<string, Set<string>>;

function analyze(files: Record<string, string>) {
  const production: Graph = new Map();
  const inclusive: Graph = new Map();
  const violations: string[] = [];
  const testModules = new Set<string>();
  const owners = new Map<string, string>();
  const parsed = Object.entries(files).map(([file, source]) => {
    const scope = file === "main.rs" ? [] : file.replace(/(\/mod)?\.rs$/, "").split("/");
    const { modules, references, packets, packetAliases, sleeps, instants } = parse(source, scope);
    for (const { path, test, visible } of modules) {
      if (path.length === 1) {
        production.set(path[0]!, new Set());
        inclusive.set(path[0]!, new Set());
      }
      if (test) testModules.add(path.join("/"));
      if (visible && path.join("/") === "bridge/generated")
        violations.push(file + " exposes bridge::generated");
    }
    return { file, scope, references, packets, packetAliases, sleeps, instants };
  });
  production.set("main", new Set());
  inclusive.set("main", new Set());
  for (const { file, scope, references, packets, packetAliases, sleeps, instants } of parsed) {
    const fileModule = scope[0] ?? "main";
    assert.ok(production.has(fileModule), "Undeclared top-level module for " + file);
    const testFile = scope.some((_, i) => testModules.has(scope.slice(0, i + 1).join("/")));
    if (!testFile) {
      if (["domain", "automation", "scripting", "lite"].includes(fileModule)) {
        for (const fn of sleeps) {
          const site = file + "::" + fn;
          if (!TIMER_OWNERS.has(site))
            violations.push(site + " should use domain::wait or domain::poll");
        }
      }
      if (["remote", "fleet"].includes(fileModule)) {
        for (const fn of instants) {
          const site = file + "::" + fn;
          if (!INSTANT_OWNERS.has(site))
            violations.push(site + " should use Moment, since Instant stops while the Mac sleeps");
        }
      }
      for (const test of packetAliases) {
        if (!test) violations.push("Aliased Packet import in " + file);
      }
      for (const { format, command, test } of packets) {
        if (test) continue;
        const variant = format?.match(/^(?:\w+::)*Format::(\w+)$/)?.[1];
        if (!variant || !command || !/^"[^"\\]*"$/.test(command)) {
          violations.push("Non-literal packet key in " + file);
          continue;
        }
        const key = variant + " " + command;
        const owner = owners.get(key);
        if (owner) violations.push(`Duplicate packet ${key} in ${owner} and ${file}`);
        owners.set(key, file);
      }
    }
    for (const { from, path, test } of references) {
      const [to] = path;
      if (!to || to === from) continue;
      const prod = !testFile && !test;
      if (prod && from === "bridge" && to === "ruffle_core") {
        const name = path.join("::");
        if (name !== "ruffle_core::external::Value") violations.push(file + " imports " + name);
      }
      if (
        (to === "windows" && from !== "app") ||
        (to === "app" && from !== "main") ||
        (to === "fleet" && ["accounts", "tabs", "schedules"].includes(from)) ||
        (from === "fleet" && to === "remote") ||
        (from === "tabs" && ["remote", "schedules"].includes(to)) ||
        ((to === "gpui" || to === "mira_ui") && prod && HEADLESS.has(from)) ||
        ((to === "ruffle" || to === "ruffle_core") && prod && RUFFLE_FREE.has(from))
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

test("src respects layer boundaries and has no cycles", () => {
  const root = new URL("../src/", import.meta.url);
  const files = readdirSync(root, { recursive: true, encoding: "utf8" }).filter((file) =>
    file.endsWith(".rs"),
  );
  const result = analyze(
    Object.fromEntries(files.map((file) => [file, readFileSync(new URL(file, root), "utf8")])),
  );
  assert.deepEqual(result.violations, []);
  assert.deepEqual(cycles(result), { prod: [], testOnly: [] });
});

test("production packet types have unique literal format and command pairs", () => {
  const packet = (name: string, format: string) => `
    impl Packet for ${name} {
      const FORMAT: Format = Format::${format};
      const CMD: &'static str = "mtls";
    }
  `;
  const result = analyze({
    "main.rs": 'const CMD: &str = "mtls"; mod a; mod b; #[cfg(test)] mod fixtures;',
    "a.rs": packet("Update", "Json") + packet("Line", "Str"),
    "b.rs":
      "use crate::bridge::Packet as WirePacket;" +
      packet("Other", "Json") +
      'impl bridge::Packet for MacroKey { format_macro!(); const CMD: &\'static str = "x"; }' +
      "#[cfg(test)] mod tests { use crate::bridge::Packet as TestPacket; }" +
      "#[cfg(test)]" +
      packet("Fake", "Str"),
    "fixtures.rs":
      packet("Fixture", "Json") +
      "impl Packet for Alias { const FORMAT: Format = Format::Json; const CMD: &'static str = Other::CMD; }",
  });
  assert.deepEqual(result.violations, [
    "Aliased Packet import in b.rs",
    'Duplicate packet Json "mtls" in a.rs and b.rs',
    "Non-literal packet key in b.rs",
  ]);
});

test("game waits use shared timers outside scheduled work and tests", () => {
  const wait = "async fn wait() { loop { sleep(POLL).await; } }";
  const result = analyze({
    "main.rs": "mod domain; mod automation; mod scripting; mod lite; mod ruffle;",
    "domain/mod.rs": "mod player; #[cfg(test)] mod testing;" + wait,
    "domain/player.rs": `
      async fn landed() { sleep(JOIN_TIMEOUT).await; }
      async fn walk() { tokio::select! { () = tokio::time::sleep(POLL) => {} } }
      #[tokio::test] ${wait}
      #[cfg(test)] mod tests { ${wait} }
    `,
    "domain/testing.rs": wait,
    "automation/boosts.rs": "async fn run() { sleep(CHECK_EVERY).await; }" + wait,
    "automation/drops.rs":
      "use tokio::time::sleep as delay; async fn check() { delay(TICK).await; }",
    "scripting/skua/wait.rs": "async fn ready() { sleep_until(deadline).await; }",
    "lite/mod.rs": wait,
    "ruffle/mod.rs": wait,
  });
  assert.deepEqual(result.violations, [
    "domain/mod.rs::wait should use domain::wait or domain::poll",
    "domain/player.rs::walk should use domain::wait or domain::poll",
    "automation/boosts.rs::wait should use domain::wait or domain::poll",
    "automation/drops.rs::check should use domain::wait or domain::poll",
    "scripting/skua/wait.rs::ready should use domain::wait or domain::poll",
    "lite/mod.rs::wait should use domain::wait or domain::poll",
  ]);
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

test("fleet reads accounts, tabs and schedules and stays independent of its viewers", () => {
  const result = analyze({
    "main.rs":
      "mod accounts; mod tabs; mod schedules; mod fleet; mod remote; mod windows; mod app;",
    "accounts.rs": "use crate::fleet;",
    "tabs.rs": "#[cfg(test)] mod tests { use crate::fleet::view; }",
    "schedules.rs": "use crate::fleet;",
    "fleet/mod.rs":
      "use crate::{accounts, tabs, schedules, remote, windows}; #[cfg(test)] use crate::app;",
    "remote.rs": "use crate::fleet;",
    "windows.rs": "use crate::fleet;",
    "app.rs": "use crate::fleet;",
  });
  assert.deepEqual(result.violations, [
    "accounts.rs imports fleet",
    "tabs.rs imports fleet",
    "schedules.rs imports fleet",
    "fleet/mod.rs imports remote",
    "fleet/mod.rs imports windows",
    "fleet/mod.rs imports app",
  ]);
});

test("tabs stays independent of views, remote and schedules, including tests", () => {
  const result = analyze({
    "main.rs": "mod tabs; mod windows; mod remote; mod schedules;",
    "tabs/mod.rs": "use crate::windows::Client; #[cfg(test)] mod tests;",
    "tabs/tests.rs": "use crate::{remote, schedules::Scheduler};",
  });
  assert.deepEqual(result.violations, [
    "tabs/mod.rs imports windows",
    "tabs/tests.rs imports remote",
    "tabs/tests.rs imports schedules",
  ]);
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

test("test-only fields, variants, arms and statements leave production siblings visible", () => {
  for (const source of [
    "struct Player { #[cfg(test)] probe: Result<(), mira_ui::Probe>, view: gpui::View }",
    "struct Player(#[cfg(test)] Option<mira_ui::Probe>, gpui::View);",
    "enum Event { #[cfg(test)] Probe(mira_ui::Probe), View(gpui::View) }",
    "fn run(n: i32) { match n { #[cfg(test)] 0 => mira_ui::probe(), _ => gpui::run() } }",
    "fn check(n: i32) { match n { #[cfg(test)] 0 => n < 1, _ => gpui::ready() } }",
    "enum Flags { #[cfg(test)] Probe = 1 << 2, Real = gpui::FLAG }",
    "fn run(x: X) { match x { #[cfg(test)] X::Probe { n } => mira_ui::probe(n), _ => gpui::run() } }",
    "fn run() { #[cfg(test)] { mira_ui::probe(); } if gpui::ready() {} }",
    "fn run() { #[cfg(test)] while i < n { i += 1; } gpui::run(); }",
  ]) {
    const result = analyze({ "main.rs": "mod ruffle;", "ruffle.rs": source });
    assert.deepEqual(result.violations, ["ruffle.rs imports gpui"], source);
  }
});

test("remote and fleet code cannot read the clock that stops while the Mac sleeps", () => {
  const source = `
    fn check() { let at = std::time::Instant::now(); }
    fn passed() { let at = seen.unwrap_or_else(Instant::now); }
    fn executor(cx: &App) { let at = cx.background_executor().now(); }
    fn allowed() { let at = Moment::now(); }
    #[cfg(test)] mod tests { fn check() { let at = Instant::now(); } }
  `;
  const result = analyze({
    "main.rs": "mod remote; mod fleet; mod windows;",
    "remote/tabs.rs": source,
    "fleet/servers.rs": source,
    "windows/glance.rs": source,
  });
  assert.deepEqual(
    result.violations,
    ["remote/tabs.rs", "fleet/servers.rs"].flatMap((file) =>
      ["check", "passed", "executor"].map(
        (fn) => `${file}::${fn} should use Moment, since Instant stops while the Mac sleeps`,
      ),
    ),
  );
});

test("commas in a test item and its nested types stay test-only", () => {
  const result = analyze({
    "main.rs": "mod ruffle;",
    "ruffle.rs": `
      impl Player {
        #[cfg(test)] fn inspect<T, U>() where T: Copy, U: gpui::Render { gpui::run(); }
      }
      struct Player { #[cfg(test)] view: Result<fn() -> Vec<(u32, u32)>, gpui::View>, id: u32 }
      struct Flags { #[cfg(test)] view: Pair<T<{ 1 + 2 }>, gpui::View>, id: u32 }
      struct Panel { #[cfg(test)] view: Result<ty!{}, gpui::View>, id: u32 }
      fn choose(x: X) {
        #[cfg(test)] let check = |a, b| gpui::test(a, b);
        match { x } {
          #[cfg(test)] X::A => |a, b| -> Result<(), gpui::Error> { todo!() },
          #[cfg(test)] X::B => async |a, b| gpui::test(a, b).await,
          #[cfg(test)] X::C { n } if n < 1 => gpui::probe(n),
          _ => add,
        }
      }
      #[cfg(test)] mod tools { enum E { A, B(gpui::View) } }
    `,
  });
  assert.deepEqual(result.violations, []);
});

test("ruffle-free production code cannot use ruffle or ruffle_core", () => {
  for (const name of RUFFLE_FREE) {
    const file = name + ".rs";
    const result = analyze({
      "main.rs": "mod " + name + "; mod ruffle;",
      [file]: `
        use crate::ruffle::Runtime;
        use ruffle_core::Player;
        fn run(_: &ruffle_core::Player) {}
        #[cfg(test)] mod tests { use crate::ruffle::Runtime; use ruffle_core::Player; }
      `,
    });
    assert.deepEqual(result.violations, [
      file + " imports ruffle",
      file + " imports ruffle_core",
      file + " imports ruffle_core",
    ]);
  }
});

test("production bridge code can only import Value from ruffle_core", () => {
  const result = analyze({
    "main.rs": "mod bridge;",
    "bridge/mod.rs": `
      pub(crate) use ruffle_core::external::Value;
      use ruffle_core::{Player, external::ExternalInterfaceProvider};
      use ruffle_core::external::*;
      fn run(_: &ruffle_core::context::UpdateContext) {}
      #[cfg(test)] use ruffle_core::PlayerBuilder;
      #[cfg(test)] mod fixtures;
    `,
    "bridge/fixtures.rs": "use ruffle_core::Player;",
  });
  assert.deepEqual(result.violations, [
    "bridge/mod.rs imports ruffle_core::Player",
    "bridge/mod.rs imports ruffle_core::external::ExternalInterfaceProvider",
    "bridge/mod.rs imports ruffle_core::external::*",
    "bridge/mod.rs imports ruffle_core::context::UpdateContext",
  ]);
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
