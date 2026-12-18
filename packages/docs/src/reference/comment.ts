import type { JSONOutput as J } from "typedoc";

import type { Comment } from "./model.ts";

type Links = ReadonlyMap<number, string>;

function text(parts: readonly J.CommentDisplayPart[], links?: Links): string {
  return parts
    .map((part) => {
      if (links === undefined || part.kind !== "inline-tag") return part.text;
      const href = typeof part.target === "number" ? links.get(part.target) : undefined;
      return href === undefined ? `\`${part.text}\`` : `[\`${part.text}\`](${href})`;
    })
    .join("");
}

function inline(markdown: string): string {
  const fenced = /^```\w*\n([^\n]*)\n```$/.exec(markdown.trim());
  return fenced?.[1] === undefined ? markdown : `\`${fenced[1]}\``;
}

function tag(comment: Comment | undefined, ...names: readonly string[]) {
  return comment?.blockTags?.find((entry) => names.includes(entry.tag))?.content;
}

function deprecation(comment: Comment | undefined) {
  return tag(comment, "@deprecated");
}

export function isDeprecated(comment: Comment | undefined): boolean {
  return deprecation(comment) !== undefined;
}

export function deprecationMarkdown(comment: Comment | undefined, links: Links): string {
  const notice = deprecation(comment);
  return notice === undefined ? "" : `**Deprecated** ${text(notice, links)}`.trimEnd();
}

export function summaryMarkdown(comment: Comment | undefined, links: Links): string {
  return comment === undefined ? "" : text(comment.summary, links).trim();
}

export function defaultMarkdown(comment: Comment | undefined, links: Links): string {
  const value = tag(comment, "@defaultValue", "@default");
  return value === undefined ? "" : inline(text(value, links)).trim();
}

export function returnsMarkdown(comment: Comment | undefined, links: Links): string {
  const value = tag(comment, "@returns", "@return");
  return value === undefined ? "" : text(value, links).trim();
}

export function examplesMarkdown(comment: Comment | undefined, links: Links): string {
  return (comment?.blockTags ?? [])
    .filter((entry) => entry.tag === "@example")
    .map((entry) => text(entry.content, links).trim())
    .filter((block) => block !== "")
    .join("\n\n");
}

export function commentText(comment: Comment | undefined): string {
  if (comment === undefined) return "";
  const notice = deprecation(comment);
  const returns = tag(comment, "@returns", "@return");
  return [
    notice && `Deprecated ${text(notice)}`,
    text(comment.summary),
    returns && `Returns ${text(returns)}`,
  ]
    .filter(Boolean)
    .join(" ")
    .replaceAll("`", "")
    .replace(/\s+/g, " ")
    .trim();
}

export function commentMarkdown(comment: Comment, links: Links): string {
  const summary = summaryMarkdown(comment, links);
  const value = defaultMarkdown(comment, links);
  const returns = returnsMarkdown(comment, links);
  const examples = examplesMarkdown(comment, links);
  return [
    summary,
    value === "" ? "" : `Default: ${value}`,
    returns === "" ? "" : `Returns: ${returns}`,
    examples,
  ]
    .filter((block) => block !== "")
    .join("\n\n");
}
