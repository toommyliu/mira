import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

import ts from "typescript";

import { referenceMarkdown } from "../src/mirror.ts";
import {
  commentText,
  defaultMarkdown,
  deprecationMarkdown,
  isDeprecated,
  returnsMarkdown,
  summaryMarkdown,
} from "../src/reference/comment.ts";
import { failure, reference, type Reference } from "../src/reference/model.ts";
import { convert, load } from "../src/reference/project.ts";
import { previewTokens, signatureTokens, typeTokens } from "../src/reference/tokens.ts";

const fixture = (file: string) => fileURLToPath(new URL(`fixture/${file}`, import.meta.url));
const modules = [
  {
    specifier: "mira",
    slug: "",
    origin: "runtime",
    description: undefined,
    path: fixture("mira.ts"),
  },
  {
    specifier: "mira/http",
    slug: "http",
    origin: "runtime",
    description: undefined,
    path: fixture("http.ts"),
  },
  {
    specifier: "@mira/dailies",
    slug: "packages/dailies",
    origin: "vendored",
    description: "Daily and weekly quests.",
    path: fixture("dailies.ts"),
  },
] as const;
const project = await convert(modules, fixture("tsconfig.json"));
const fixtures = reference(project, modules);
const { pages, links } = fixtures;
const page = (slug: string) => {
  const found = pages.find((candidate) => candidate.slug === slug);
  assert.ok(found, `no page /reference/${slug}`);
  return found;
};

function signatureText({ pages, links }: Reference, slug: string, path: string): string {
  const page = pages.find((candidate) => candidate.slug === slug);
  const member = page?.members.find((candidate) => candidate.path === path);
  assert.ok(member?.body.kind === "call");
  const [signature] = member.body.signatures;
  assert.ok(signature);
  return signatureTokens(path, signature, links)
    .map((token) => token.text)
    .join("");
}

test("each namespace gets a page after its module's page", () => {
  assert.deepEqual(
    pages.map((candidate) => candidate.slug),
    ["", "combat", "world", "http", "packages/dailies"],
  );
});

test("a type lives with the one namespace that uses it, directly or through another type", () => {
  assert.deepEqual(
    page("combat").types.map((type) => type.name),
    ["Aura", "Target", "KillOptions", "KillError"],
  );
  assert.ok([...links.values()].includes("/reference/combat/#Aura"));
});

test("a type used by several namespaces lives on the module page", () => {
  assert.deepEqual(
    page("").types.map((type) => type.name),
    ["Query"],
  );
});

test("a @group tag puts a shared type on that namespace's page", () => {
  assert.deepEqual(
    page("world").types.map((type) => type.name),
    ["Signal", "SignalType"],
  );
  assert.ok([...links.values()].includes("/reference/world/#Signal"));
});

test("a union tagged by a literal field lists each variant with its fields", () => {
  const signal = page("world").types.find((type) => type.name === "Signal");
  assert.ok(signal?.body.kind === "variants");
  assert.deepEqual(
    signal.body.variants.map((variant) => ({
      anchor: variant.anchor,
      summary: commentText(variant.comment),
      fields: variant.properties.map((field) => [field.path, commentText(field.comment)]),
    })),
    [
      { anchor: "Signal.open", summary: "A door opened.", fields: [["door", "Which door."]] },
      { anchor: "Signal.close", summary: "", fields: [] },
    ],
  );
});

test("a type parameter's constraint keeps the alias it was written with", () => {
  assert.match(signatureText(fixtures, "world", "on"), /^yield\* on<const T extends SignalType>\(/);
});

test("a member shows what yield* gives back and how it fails", () => {
  const kill = page("combat").members.find((member) => member.path === "kill");
  assert.ok(kill?.body.kind === "call");
  const [signature] = kill.body.signatures;
  assert.ok(signature);
  assert.equal(
    signatureText(fixtures, "combat", "kill"),
    "yield* kill(query: Query, options?: KillOptions): boolean",
  );
  assert.ok(signature.result.kind === "yields");
  assert.equal(
    signature.result.error?.type === "reference" && signature.result.error.name,
    "KillError",
  );
});

test("the Markdown preview shows the call, the other fields and the failure", () => {
  const text = referenceMarkdown(page("combat"), links, new URL("https://example.org"));
  assert.match(text, /const value = yield\* aura\.refresh\(\); \/\/ boolean/);
  assert.match(text, /name: string\nlabel: string/);
  assert.match(text, /`refresh`: Refreshes the timer\. Fails with `KillError`\./);
  assert.doesNotMatch(text, /Effect\.Effect/);
});

test("runtime previews parse as declarations or calls inside a script", async () => {
  const { declarations, links } = await load();
  for (const declaration of declarations.values()) {
    const source = previewTokens(declaration, links)
      .map((token) => token.text)
      .join("");
    const { diagnostics } = ts.transpileModule(`function* script() {\n${source}\n}`, {
      reportDiagnostics: true,
    });
    assert.deepEqual(
      diagnostics?.map((diagnostic) => diagnostic.messageText),
      [],
      source,
    );
  }
});

test("a subscription shows how to read a value and close it", async () => {
  const { pages, links } = await load();
  const root = pages.find((page) => page.slug === "");
  assert.ok(root);
  const text = referenceMarkdown(root, links, new URL("https://example.org"));
  assert.ok(
    text.includes(
      [
        "// subscription: Subscription<A>",
        "const value = yield* subscription.take(); // A",
        "yield* subscription.close();",
      ].join("\n"),
    ),
  );
});

test("a member separates summary, @returns, and @defaultValue tags cleanly", () => {
  const kill = page("combat").members.find((member) => member.path === "kill");
  assert.ok(kill?.comment);
  assert.equal(summaryMarkdown(kill.comment, links), "Fights a matching monster until it dies.");
  assert.equal(returnsMarkdown(kill.comment, links), "`false` if interrupted.");
  assert.equal(
    commentText(kill.comment),
    "Fights a matching monster until it dies. Returns false if interrupted.",
  );

  const options = page("combat").types.find((type) => type.name === "KillOptions");
  assert.ok(options?.body.kind === "shape");
  const retries = options.body.properties.find((field) => field.path === "retries");
  assert.ok(retries?.comment);
  assert.equal(summaryMarkdown(retries.comment, links), "");
  assert.equal(defaultMarkdown(retries.comment, links), "`3`");
});

test("a member names each way its overloads fail once", () => {
  const fails = (path: string) => {
    const member = page("combat").members.find((candidate) => candidate.path === path);
    assert.ok(member?.body.kind === "call");
    assert.equal(member.body.signatures.length, 2);
    const error = failure(member.body.signatures);
    assert.ok(error);
    return typeTokens(error, links)
      .map((token) => token.text)
      .join("");
  };
  assert.equal(fails("retreat"), "KillError");
  assert.equal(fails("surrender"), 'KillError | "refused" | "cornered"');
});

test("members of a nested object read as paths", () => {
  assert.deepEqual(
    page("world").members.map((member) => member.path),
    ["find", "listCells", "cells.list", "on"],
  );
});

test("a deprecated alias links to its replacement and keeps the migration searchable", () => {
  const world = page("world");
  const alias = world.members.find((member) => member.path === "listCells");
  assert.ok(alias?.comment);
  assert.equal(
    deprecationMarkdown(alias.comment, links),
    "**Deprecated** Since 1.2.0. Use [`World.cells.list`](/reference/world/#cells.list) before removal in 2.0.0.",
  );
  assert.equal(
    commentText(alias.comment),
    "Deprecated Since 1.2.0. Use World.cells.list before removal in 2.0.0.",
  );
  const replacement = world.members.find((member) => member.path === "cells.list");
  assert.ok(replacement);
  assert.doesNotMatch(commentText(replacement.comment), /Deprecated/);
});

test("a deprecated field links to the replacement on its type's page", () => {
  const aura = page("combat").types.find((type) => type.name === "Aura");
  assert.ok(aura?.body.kind === "shape");
  const label = aura.body.properties.find((field) => field.path === "label");
  assert.ok(label?.comment);
  assert.ok(
    deprecationMarkdown(label.comment, links).includes(
      "[`Aura.name`](/reference/combat/#Aura.name)",
    ),
  );
});

test("a deprecation is flagged on its symbol and kept out of the description", () => {
  const world = page("world");
  const alias = world.members.find((member) => member.path === "listCells");
  const replacement = world.members.find((member) => member.path === "cells.list");
  assert.ok(alias?.comment && replacement);
  assert.equal(isDeprecated(alias.comment), true);
  assert.equal(isDeprecated(replacement.comment), false);
  assert.equal(summaryMarkdown(alias.comment, links), "");
});

test("a module without namespaces is one page imported as a namespace", () => {
  const http = page("http");
  assert.deepEqual(http.binding, { kind: "namespace", name: "Http" });
  assert.deepEqual(
    http.members.map((member) => member.path),
    ["request"],
  );
  assert.deepEqual(
    http.types.map((type) => type.name),
    ["Response", "RequestError"],
  );
});

test("a vendored package's generator shows what yield* gives back", () => {
  const dailies = page("packages/dailies");
  assert.equal(dailies.origin, "vendored");
  assert.equal(commentText(dailies.comment), "Daily and weekly quests.");
  assert.equal(
    signatureText(fixtures, "packages/dailies", "wheelOfDoom"),
    "yield* wheelOfDoom(): Spin",
  );
  assert.ok([...links.values()].includes("/reference/packages/dailies/#Spin"));
});

test("documented fields inside intersection and union aliases are surfaced", async () => {
  const runtime = await load();
  const http = runtime.pages.find((candidate) => candidate.slug === "http");
  const options = http?.types.find((type) => type.name === "Options");
  assert.ok(options?.body.kind === "alias");
  assert.deepEqual(
    options.body.properties.map((field) => field.path),
    ["method", "timeout", "json"],
  );
});

test("class properties show the getter's return type", async () => {
  const { pages, links } = await load();
  const script = pages.find((page) => page.slug === "script");
  assert.ok(script);
  const text = referenceMarkdown(script, links, new URL("https://example.org"));
  assert.match(text, /aborted: boolean/);
});

test("script signatures show the yielded result and omit the scope supplied by Mira", async () => {
  const runtime = await load();
  assert.equal(
    signatureText(runtime, "packages/dailies", "eldersBlood"),
    "yield* eldersBlood(): EldersBloodResult",
  );
  assert.match(
    signatureText(runtime, "wait", "until"),
    /^yield\* until\(\s*condition: Body<boolean>,/,
  );
});
