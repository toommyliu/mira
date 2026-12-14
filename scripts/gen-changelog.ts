import { readFile, writeFile } from "node:fs/promises";
import { parseArgs } from "node:util";

import { changelogFile, changelogPath } from "./release.ts";

const rootChangelogPath = new URL("../CHANGELOG.md", import.meta.url);

export function rootChangelog(docs: string): string {
  return [
    `<!-- Generated from ${changelogFile} by pnpm gen:changelog -->`,
    "",
    "# Changelog",
    "",
    docs.replace(/^---\n[\s\S]*?\n---\n+/, ""),
  ].join("\n");
}

async function main(): Promise<void> {
  const { values } = parseArgs({ options: { check: { type: "boolean", default: false } } });
  const expected = rootChangelog(await readFile(changelogPath, "utf8"));
  const existing = await readFile(rootChangelogPath, "utf8").catch(() => null);
  if (existing === expected) return;
  if (values.check) {
    console.error(
      `CHANGELOG.md is out of date. Edit ${changelogFile}, then run pnpm gen:changelog`,
    );
    process.exitCode = 1;
    return;
  }
  await writeFile(rootChangelogPath, expected);
}

if (import.meta.main) await main();
