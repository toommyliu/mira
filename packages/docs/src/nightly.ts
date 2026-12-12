import type { satteriHighlightPlugin } from "@astrojs/markdown-satteri";

import { nightlyBuild } from "../../../scripts/release.ts";
import type { Unreleased } from "./version.ts";

export type Notes = {
  readonly since: string;
  readonly builds: readonly { readonly heading: string; readonly markdown: string }[];
};

const shown = new Set(["feat", "fix", "perf", "chore"]);

const conventional = /^([a-z]+)(?:\([^)]*\))?(!)?: (.+?)(?: \(#(\d+)\))?$/;

function item(subject: string, repository: string): string[] {
  const [, type, breaking, text, pr] = conventional.exec(subject) ?? [];
  if (type === undefined || text === undefined || !shown.has(type)) return [];
  const lead = breaking === "!" ? "**Breaking.** " : "";
  const link = pr === undefined ? "" : ` ([#${pr}](${repository}/pull/${pr}))`;
  return [`- ${lead}${text.charAt(0).toUpperCase()}${text.slice(1)}${link}`];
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
      const { date, run } = nightlyBuild(version);
      const heading = `${date} · Build #${run}`;
      const release = `[GitHub release](${repository}/releases/tag/v${version})`;
      const list = items.length === 0 ? "Only internal changes." : items.join("\n");
      return { heading, markdown: `${release}\n\n${list}` };
    }),
  };
}
