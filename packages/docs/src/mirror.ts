import type { Route } from "./routes.ts";
import {
  defaultMarkdown,
  deprecationMarkdown,
  examplesMarkdown,
  returnsMarkdown,
  summaryMarkdown,
} from "./reference/comment.ts";
import {
  type Comment,
  type Declaration,
  failure,
  type Member,
  type Page,
  type TypeNode,
  typeMembers,
} from "./reference/model.ts";
import { load } from "./reference/project.ts";
import {
  importTokens,
  listsMethods,
  previewTokens,
  signatureTokens,
  type Token,
  typeTokens,
  valueTokens,
} from "./reference/tokens.ts";
import { url } from "./version.ts";

const text = (tokens: readonly Token[]) => tokens.map((token) => token.text).join("");
const fence = (code: string, language = "ts") => `\`\`\`${language}\n${code}\n\`\`\``;

function comment(
  value: Comment | undefined,
  links: ReadonlyMap<number, string>,
  error?: TypeNode,
): string[] {
  const defaultValue = defaultMarkdown(value, links);
  const returns = returnsMarkdown(value, links);
  return [
    deprecationMarkdown(value, links),
    summaryMarkdown(value, links),
    defaultValue === "" ? "" : `Default: ${defaultValue}`,
    returns === "" ? "" : `Returns: ${returns}`,
    error === undefined ? "" : `Fails with \`${text(typeTokens(error, links))}\`.`,
    examplesMarkdown(value, links),
  ].filter((markdown) => markdown !== "");
}

function member(entry: Member, owner: string | undefined, links: ReadonlyMap<number, string>) {
  const path = owner === undefined ? entry.path : `${owner}.${entry.path}`;
  const body = entry.body;
  const code =
    body.kind === "call"
      ? body.signatures.map((signature) => text(signatureTokens(path, signature, links))).join("\n")
      : text(valueTokens({ ...entry, path, body }, links));
  return [`### ${entry.path}`, fence(code), ...memberComment(entry, links)];
}

function memberComment({ body, comment: docs }: Member, links: ReadonlyMap<number, string>) {
  return comment(docs, links, body.kind === "call" ? failure(body.signatures) : undefined);
}

function fields(members: readonly Member[], links: ReadonlyMap<number, string>): string[] {
  const described = members.flatMap((entry) => {
    const markdown = memberComment(entry, links);
    return markdown.length === 0 ? [] : [`- \`${entry.path}\`: ${markdown.join(" ")}`];
  });
  return described.length === 0 ? [] : [described.join("\n")];
}

function declaration(entry: Declaration, links: ReadonlyMap<number, string>) {
  const head = [`### ${entry.name}`];
  if (entry.body.kind === "variants") {
    return [
      ...head,
      ...comment(entry.comment, links),
      ...entry.body.variants.flatMap((variant) => [
        `#### ${variant.name}`,
        fence(text(typeTokens(variant.type, links))),
        ...comment(variant.comment, links),
        ...fields(variant.properties, links),
      ]),
    ];
  }
  return [
    ...head,
    fence(text(previewTokens(entry, links)), listsMethods(entry) ? "text" : "ts"),
    ...comment(entry.comment, links),
    ...fields(typeMembers(entry), links),
  ];
}

export function referenceMarkdown(
  page: Page,
  links: ReadonlyMap<number, string>,
  site: URL,
): string {
  const namespaces = page.namespaces.map(
    (namespace) =>
      `- [${namespace.title}](${new URL(url(`/reference/${namespace.slug}.md`), site).href})`,
  );
  const allCalls = page.members.every((entry) => entry.body.kind === "call");
  return [
    `# ${page.title}`,
    page.binding?.kind === "named"
      ? `Namespace in \`${page.specifier}\`.`
      : `Package \`${page.specifier}\`.`,
    ...(page.binding === undefined
      ? []
      : [fence(text(importTokens(page.binding, page.specifier)))]),
    ...comment(page.comment, links),
    ...(namespaces.length === 0 ? [] : ["## Namespaces", namespaces.join("\n")]),
    ...(page.members.length === 0
      ? []
      : [
          allCalls ? "## Functions" : "## Members",
          ...page.members.flatMap((entry) => member(entry, page.binding?.name, links)),
        ]),
    ...(page.types.length === 0
      ? []
      : ["## Types", ...page.types.flatMap((entry) => declaration(entry, links))]),
  ].join("\n\n");
}

export async function markdownOf(route: Route, site: URL): Promise<string> {
  if (route.content.kind === "doc") {
    const body = (route.content.entry.body ?? "").replaceAll("](/", `](${url("/")}`);
    return `# ${route.title}\n\n${body}`.trim();
  }
  const { links } = await load();
  const absolute = new Map([...links].map(([id, href]) => [id, new URL(href, site).href]));
  return referenceMarkdown(route.content.page, absolute, site);
}
