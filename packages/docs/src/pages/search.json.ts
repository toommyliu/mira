import type { APIRoute } from "astro";
import { getCollection, render } from "astro:content";

import { commentText, isDeprecated } from "../reference/comment.ts";
import { load } from "../reference/project.ts";
import { plainText } from "../routes.ts";
import { url } from "../version.ts";

export type Group = "namespace" | "function" | "type" | "doc";

export type Entry = {
  readonly title: string;
  readonly kind: string;
  readonly group: Group;
  readonly href: string;
  readonly context: string;
  readonly code: boolean;
  readonly deprecated: boolean;
  readonly text: string;
};

export const GET: APIRoute = async () => {
  const entries: Entry[] = [];
  for (const doc of await getCollection("docs")) {
    const href = url(`/${doc.id}/`);
    entries.push({
      title: doc.data.title,
      kind: "page",
      group: "doc",
      href,
      context: "",
      code: false,
      deprecated: false,
      text: plainText(doc.body ?? ""),
    });
    const { headings } = await render(doc);
    for (const heading of headings.filter((heading) => heading.depth <= 3)) {
      entries.push({
        title: heading.text,
        kind: "section",
        group: "doc",
        href: `${href}#${heading.slug}`,
        context: doc.data.title,
        code: false,
        deprecated: false,
        text: "",
      });
    }
  }
  const { pages, links } = await load();
  for (const page of pages) {
    const href = url(page.slug === "" ? "/reference/" : `/reference/${page.slug}/`);
    const owner = page.binding?.name;
    entries.push({
      title: page.title,
      kind: page.binding?.kind === "named" ? "namespace" : "package",
      group: "namespace",
      href,
      context: page.binding?.kind === "named" ? page.specifier : "",
      code: true,
      deprecated: isDeprecated(page.comment),
      text: commentText(page.comment),
    });
    for (const member of page.members) {
      entries.push({
        title: owner === undefined ? member.path : `${owner}.${member.path}`,
        kind: member.body.kind === "call" ? "function" : "property",
        group: "function",
        href: `${href}#${member.anchor}`,
        context: page.specifier,
        code: true,
        deprecated: isDeprecated(member.comment),
        text: commentText(member.comment),
      });
    }
    for (const type of page.types) {
      entries.push({
        title: type.name,
        kind: type.keyword,
        group: "type",
        href: `${href}#${type.anchor}`,
        context: page.title,
        code: true,
        deprecated: isDeprecated(type.comment),
        text: commentText(type.comment),
      });
      if (type.body.kind === "shape") {
        for (const member of [...type.body.properties, ...type.body.methods]) {
          if (!isDeprecated(member.comment)) continue;
          const target = links.get(member.id);
          if (target === undefined) continue;
          entries.push({
            title: `${type.name}.${member.path}`,
            kind: member.body.kind === "call" ? "method" : "field",
            group: "type",
            href: target,
            context: page.title,
            code: true,
            deprecated: true,
            text: commentText(member.comment),
          });
        }
      }
      if (type.body.kind !== "variants") continue;
      for (const variant of type.body.variants) {
        entries.push({
          title: variant.name,
          kind: "variant",
          group: "type",
          href: `${href}#${variant.anchor}`,
          context: type.name,
          code: true,
          deprecated: isDeprecated(variant.comment),
          text: commentText(variant.comment),
        });
      }
    }
  }
  return new Response(JSON.stringify(entries), {
    headers: { "content-type": "application/json" },
  });
};
