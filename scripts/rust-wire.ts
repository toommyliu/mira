export function tokens(source: string): string[] {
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

function joinTokens(tokens: string[]) {
  return tokens
    .map((token, i) =>
      i && /^\w/.test(token) && /\w$/.test(tokens[i - 1] ?? "") ? " " + token : token,
    )
    .join("");
}

export function split(input: string[], context: string): string[] {
  const members: string[] = [];
  const stack: string[] = [];
  const closing = new Map([
    ["(", ")"],
    ["{", "}"],
    ["[", "]"],
    ["<", ">"],
  ]);
  let from = 0;
  for (const [i, token] of input.entries()) {
    const end = closing.get(token);
    if (end) stack.push(end);
    else if (/^[)\]}>]$/.test(token)) {
      if (stack.pop() !== token) throw new Error(`Unmatched ${token} in ${context}`);
    } else if (!stack.length && token === ",") {
      if (from === i) throw new Error(`Empty member in ${context}`);
      members.push(joinTokens(input.slice(from, i)));
      from = i + 1;
    }
  }
  if (stack.length) throw new Error(`Unterminated member in ${context}`);
  if (from < input.length) members.push(joinTokens(input.slice(from)));
  if (!members.length) throw new Error(`Empty ${context}`);
  return members;
}

export function rustField(field: string, context: string, camel: boolean) {
  const match = field.match(
    /^(?:#\[serde\(([^)]*)\)\])?(?:pub |pub\((?:crate|super)\))?([a-z][a-z0-9]*(?:_[a-z0-9]+)*):(.+)$/,
  );
  if (!match?.[2] || !match[3]) throw new Error(`Unsupported field in ${context}: ${field}`);
  const [, rule, name, type] = match;
  const rename = rule?.match(/^rename="([A-Za-z_]\w*)"$/)?.[1];
  const key = rename ?? (camel ? name.replace(/_(\w)/g, (_, c: string) => c.toUpperCase()) : name);
  return { key, type, rule: rename ? undefined : rule };
}

const builtin = /^(?:String|bool|Option|Vec|Box|[iu](?:8|16|32|64|128|size)|f32|f64)$/;

function imports(tree: string, prefix: string, bind: (local: string, path: string) => void) {
  const group = tree.match(/^(?:(\w+(?:::\w+)*)::)?\{(.+)\}$/);
  if (group?.[2]) {
    for (const child of split(tokens(group[2]), tree)) {
      imports(child, prefix + (group[1] ? group[1] + "::" : ""), bind);
    }
    return;
  }
  const leaf = tree.match(/^(\w+(?:::\w+)*)(?: as (\w+))?$/);
  if (!leaf?.[1]) throw new Error(`Unsupported Rust import ${prefix}${tree}`);
  if (leaf[2] === "_") return;
  const path = (prefix + leaf[1]).replace(/::self$/, "");
  bind(leaf[2] ?? path.slice(path.lastIndexOf(":") + 1), path);
}

export class RustModule {
  readonly path: string;
  private readonly input: string[];
  private readonly declarations = new Map<string, number>();
  private readonly bindings = new Map<string, string>();

  constructor(path: string, source: string) {
    this.path = path;
    const input = tokens(source);
    this.input = input;
    const uses: string[] = [];
    let depth = 0;
    for (const [i, token] of input.entries()) {
      if (token === "{") depth++;
      else if (token === "}") depth--;
      else if (depth === 0 && token === "use" && input[i + 1] !== "<") {
        const end = input.indexOf(";", i);
        if (end < 0) throw new Error(`Unterminated import in ${path}`);
        uses.push(joinTokens(input.slice(i + 1, end)));
      } else if (!depth && ["enum", "struct", "type", "union", "mod", "trait"].includes(token)) {
        const name = input[i + 1];
        if (!name) throw new Error(`Missing ${token} name in ${path}`);
        this.bind(name, `${path}::${name}`);
        this.declarations.set(name, i);
      }
    }
    const pending = new Map<string, string>();
    for (const tree of uses) {
      imports(tree, "", (local, imported) => {
        if (pending.has(local)) throw new Error(`Ambiguous ${local} in ${path}`);
        pending.set(local, imported);
      });
    }

    const roots = new Map([
      ["crate", path.startsWith("mira_protocol::") ? "mira_protocol" : ""],
      ["super", path.split("::").slice(0, -1).join("::")],
      ["self", path],
    ]);
    const resolving = new Set<string>();
    const resolveImport = (local: string): string => {
      const imported = pending.get(local);
      if (!imported) return this.bindings.get(local) ?? local;
      if (resolving.has(local)) throw new Error(`Cyclic import ${local} in ${path}`);
      resolving.add(local);
      const [root, ...rest] = imported.split("::");
      if (!root) throw new Error(`Missing import root in ${path}`);
      const base = roots.get(root) ?? (root === local ? root : resolveImport(root));
      const resolved = [base, ...rest].filter(Boolean).join("::");
      this.bind(local, resolved);
      resolving.delete(local);
      pending.delete(local);
      return resolved;
    };
    for (const local of pending.keys()) resolveImport(local);
  }

  private bind(name: string, path: string) {
    if (this.bindings.has(name)) throw new Error(`Ambiguous ${name} in ${this.path}`);
    this.bindings.set(name, path);
  }

  resolve(type: string, context = this.path): string {
    const [root, ...rest] = type.split("::");
    if (!root) throw new Error(`Missing type in ${this.path}`);
    const path = this.bindings.get(root);
    if (path) return [path, ...rest].join("::");
    if (builtin.test(type) || /^(?:std|serde_json|chrono|uuid|gpui)::/.test(type)) return type;
    if (type.startsWith("crate::")) return type.slice(7);
    throw new Error(`Unresolved ${type} in ${context}`);
  }

  implementation(header: string): string {
    const prefix = tokens(`impl ${header} {`);
    const matches: string[] = [];
    let depth = 0;
    for (const [i, token] of this.input.entries()) {
      if (token === "{") depth++;
      else if (token === "}") depth--;
      else if (depth === 0 && token === "impl" && prefix.every((t, j) => this.input[i + j] === t)) {
        const previous = Math.max(this.input.lastIndexOf(";", i), this.input.lastIndexOf("}", i));
        const attrs = this.input.slice(previous + 1, i).join("");
        if (attrs) throw new Error(`Unsupported attributes on impl ${header} in ${this.path}`);
        matches.push(joinTokens(this.body(i + prefix.length - 1, "}", header)));
      }
    }
    if (matches.length === 0) throw new Error(`Missing impl ${header} in ${this.path}`);
    if (matches.length > 1) throw new Error(`Duplicate impl ${header} in ${this.path}`);
    return matches[0]!;
  }

  handler(request: string, name: RegExp) {
    const context = `${this.path}::${request}`;
    const bodies: string[][] = [];
    let depth = 0;
    for (const [i, token] of this.input.entries()) {
      if (token === "{") depth++;
      else if (token === "}") depth--;
      else if (!depth && token === "fn" && name.test(this.input[i + 1] ?? "")) {
        if (this.input[i + 2] !== "(") throw new Error(`Unsupported handler in ${context}`);
        const params = this.body(i + 2, ")", context);
        if (!`,${params.join("")},`.includes(`,request:${request},`)) continue;
        const start = this.input.indexOf("{", i + 3 + params.length);
        if (start < 0) throw new Error(`Missing handler body in ${context}`);
        bodies.push(this.body(start, "}", context));
      }
    }
    if (bodies.length !== 1) throw new Error(`Expected one reply handler for ${context}`);
    return bodies[0]!;
  }

  serialized(name: string) {
    const start = this.declarations.get(name);
    const context = `${this.path}::${name}`;
    if (start === undefined) throw new Error(`Missing top-level declaration ${context}`);
    const input = this.input;
    const previous = Math.max(input.lastIndexOf(";", start), input.lastIndexOf("}", start));
    const header = input
      .slice(previous + 1, start)
      .join("")
      .replace(/pub(?:\((?:crate|super)\))?$/, "");
    const attrs = header.match(/^#\[derive\(([\w,:]*)\)\](?:#\[serde\(([^)]*)\)\])?$/);
    if (
      !attrs?.[1]
        ?.split(",")
        .some(
          (derive) =>
            derive === "serde::Serialize" ||
            (derive === "Serialize" && this.resolve(derive) === "serde::Serialize"),
        )
    ) {
      throw new Error(`Unsupported Serialize declaration for ${context}: ${header}`);
    }
    let open = start + 2;
    const parameters: string[] = [];
    if (input[open] === "<") {
      const params = this.body(open, ">", context);
      parameters.push(...split(params, context));
      if (!parameters.every((p) => /^[A-Z]$/.test(p)))
        throw new Error(`Unsupported generics for ${context}`);
      open += params.length + 2;
    }
    const kind = input[start] === "struct" && input[open] === "(" ? "newtype" : input[start];
    if (kind !== "newtype" && ((kind !== "enum" && kind !== "struct") || input[open] !== "{")) {
      throw new Error(`Unsupported reply declaration for ${context}`);
    }
    return {
      kind,
      parameters,
      rules: attrs[2] ? split(tokens(attrs[2]), context) : [],
      members: split(this.body(open, kind === "newtype" ? ")" : "}", context), context),
    };
  }

  members(
    kind: "enum" | "struct" | "newtype",
    name: string,
    rules: readonly string[],
    argument?: string,
  ): string[] {
    const start = this.declarations.get(name);
    const context = `${this.path}::${name}`;
    if (start === undefined) throw new Error(`Missing top-level declaration ${context}`);
    const input = this.input;
    const previous = Math.max(input.lastIndexOf(";", start), input.lastIndexOf("}", start));
    const header = input
      .slice(previous + 1, start)
      .join("")
      .replace(/#\[derive\([\w,:]*\)\]/g, "")
      .replace(/pub(?:\((?:crate|super)\))?$/, "");
    if (input[start] === "type" && kind === "enum" && !argument && !header) {
      const end = input.indexOf(";", start);
      const alias = input
        .slice(start + 2, end)
        .join("")
        .match(/^=(\w+)<(\w+)>$/);
      if (end < 0 || !alias?.[1] || !alias[2]) throw new Error(`Unsupported alias ${context}`);
      return this.members(kind, alias[1], rules, alias[2]);
    }
    const generic = input
      .slice(start + 2, start + 5)
      .join("")
      .match(/^<([PT])>$/)?.[1];
    const lifetime = /^<'\w+>$/.test(input.slice(start + 2, start + 6).join(""));
    const open = start + (generic ? 5 : lifetime ? 6 : 2);
    const serde = header.match(/^#\[serde\(([^)]*)\)\]$/)?.[1];
    const actual = serde ? split(tokens(serde), context) : [];
    const [left, right] = kind === "newtype" ? ["(", ")"] : ["{", "}"];
    if (
      input[start] !== (kind === "newtype" ? "struct" : kind) ||
      input[open] !== left ||
      Boolean(generic) !== Boolean(argument) ||
      (header && !serde) ||
      actual.toSorted().join() !== rules.toSorted().join()
    ) {
      throw new Error(`Unsupported ${kind} or serde declaration for ${context}: ${header}`);
    }
    const body = this.body(open, right, context);
    return split(
      argument ? body.map((token) => (token === generic ? argument : token)) : body,
      context,
    );
  }

  private body(open: number, right: string, context: string) {
    const input = this.input;
    let depth = 1;
    for (let i = open + 1; i < input.length; i++) {
      if (input[i] === input[open]) depth++;
      if (input[i] === right && --depth === 0) return input.slice(open + 1, i);
    }
    throw new Error(`Unterminated ${context}`);
  }
}
