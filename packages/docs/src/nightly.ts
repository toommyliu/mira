import type { satteriHighlightPlugin } from "@astrojs/markdown-satteri";

import type { Unreleased } from "./version.ts";

export type Notes = {
  readonly since: string;
  readonly builds: readonly { readonly version: string; readonly markdown: string }[];
};

const shown = new Set(["feat", "fix", "perf", "chore"]);

const conventional = /^([a-z]+)(?:\([^)]*\))?(!)?: (.+?)(?: \(#(\d+)\))?$/;

const buildDate = /-nightly\.(\d{4})(\d{2})(\d{2})\./;

function item(subject: string, repository: string): string[] {
  const [, type, breaking, text, pr] = conventional.exec(subject) ?? [];
  if (type === undefined || text === undefined || !shown.has(type)) return [];
  const lead = breaking === "!" ? "**Breaking.** " : "";
  const link = pr === undefined ? "" : ` ([#${pr}](${repository}/pull/${pr}))`;
  return [`- ${lead}${text.charAt(0).toUpperCase()}${text.slice(1)}${link}`];
}

function day(version: string): string {
  const [, year, month, date] = buildDate.exec(version) ?? [];
  return new Date(`${year}-${month}-${date}T00:00:00Z`).toLocaleDateString("en-US", {
    dateStyle: "long",
    timeZone: "UTC",
  });
}

export const rawAsText: ReturnType<typeof satteriHighlightPlugin> = {
  name: "raw-as-text",
  raw: (node) => ({ type: "text", value: node.value }),
};

export function nightlyNotes({ since, builds }: Unreleased, repository: string): Notes | undefined {
  if (builds.length === 0) return undefined;
  return {
    since,
    builds: builds.map(({ version, subjects }) => {
      const items = subjects.flatMap((subject) => item(subject, repository));
      const release = `${day(version)} · [GitHub release](${repository}/releases/tag/v${version})`;
      const list = items.length === 0 ? "Only internal changes." : items.join("\n");
      return { version, markdown: `${release}\n\n${list}` };
    }),
  };
}
