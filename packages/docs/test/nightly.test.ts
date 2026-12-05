import assert from "node:assert/strict";
import { test } from "node:test";

import { createSatteriMarkdownProcessor } from "@astrojs/markdown-satteri";

import { nightlyNotes, rawAsText } from "../src/nightly.ts";

const repository = "https://github.com/owner/repo";

test("each nightly lists its app changes with its date and links to its release and pull requests", () => {
  const notes = nightlyNotes(
    {
      since: "0.3.1",
      builds: [
        {
          version: "0.3.2-nightly.20261205.45",
          subjects: [
            "feat!: rename subscription next to take and add close (#179)",
            "ci: publish eligible nightlies when main passes CI (#149)",
            "perf(skua): answer target checks in one game call",
            "docs: explain enum limitations in scripts (#90)",
          ],
        },
        {
          version: "0.3.2-nightly.20261204.42",
          subjects: [
            "fix: fit the docs header and menu on phones (#178)",
            "chore: update the Ruffle fork to the latest desktop commit (#169)",
            "Merge branch 'main'",
          ],
        },
        {
          version: "0.3.2-nightly.20261203.40",
          subjects: ["test: record UI animations frame by frame (#76)"],
        },
      ],
    },
    repository,
  );
  assert.deepEqual(notes, {
    since: "0.3.1",
    builds: [
      {
        version: "0.3.2-nightly.20261205.45",
        markdown: [
          `December 5, 2026 · [GitHub release](${repository}/releases/tag/v0.3.2-nightly.20261205.45)`,
          "",
          `- **Breaking.** Rename subscription next to take and add close ([#179](${repository}/pull/179))`,
          "- Answer target checks in one game call",
        ].join("\n"),
      },
      {
        version: "0.3.2-nightly.20261204.42",
        markdown: [
          `December 4, 2026 · [GitHub release](${repository}/releases/tag/v0.3.2-nightly.20261204.42)`,
          "",
          `- Fit the docs header and menu on phones ([#178](${repository}/pull/178))`,
          `- Update the Ruffle fork to the latest desktop commit ([#169](${repository}/pull/169))`,
        ].join("\n"),
      },
      {
        version: "0.3.2-nightly.20261203.40",
        markdown: [
          `December 3, 2026 · [GitHub release](${repository}/releases/tag/v0.3.2-nightly.20261203.40)`,
          "",
          "Only internal changes.",
        ].join("\n"),
      },
    ],
  });
});

test("no nightly since the newest release leaves nothing to show", () => {
  assert.equal(nightlyNotes({ since: "0.3.1", builds: [] }, repository), undefined);
});

test("angle brackets in a subject show as text instead of becoming HTML", async () => {
  const notes = nightlyNotes(
    {
      since: "0.3.1",
      builds: [
        {
          version: "0.3.2-nightly.20261205.45",
          subjects: [
            'chore: name release commits "chore: release <version>" (#92)',
            "fix: keep \\`<version>` as typed",
            "feat: accept ``a`<b>`` and `Array<string>` inputs",
          ],
        },
      ],
    },
    repository,
  );
  const processor = await createSatteriMarkdownProcessor({
    syntaxHighlight: false,
    hastPlugins: [rawAsText],
  });
  const html = (await processor.render(notes?.builds[0]?.markdown ?? "")).code;
  assert.match(html, /chore: release &lt;version&gt;/);
  assert.match(html, /Keep `&lt;version&gt;` as typed/);
  assert.match(html, /<code>a`&lt;b&gt;<\/code> and <code>Array&lt;string&gt;<\/code>/);
});
