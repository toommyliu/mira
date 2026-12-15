import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { history, planNightly } from "./nightly.ts";

import {
  checkNotes,
  isNewer,
  manifestRepository,
  manifestVersion,
  nightlyTitle,
  parseChanges,
  parseVersion,
  plan,
  releaseBody,
  remoteFor,
  withRelease,
  withVersion,
} from "./release.ts";
import { rootChangelog } from "./gen-changelog.ts";

const manifest = `[package]
name = "mira"
version = "0.1.2"
edition = "2024"
repository = "https://github.com/toommyliu/mira"

[workspace.dependencies]
version = "9.9.9"
`;

test("the package version and repository come from the [package] section", () => {
  assert.deepEqual(manifestVersion(manifest), { major: 0, minor: 1, patch: 2 });
  assert.deepEqual(manifestRepository(manifest), { owner: "toommyliu", name: "mira" });
  const bumped = withVersion(manifest, "0.2.0");
  assert.deepEqual(manifestVersion(bumped), { major: 0, minor: 2, patch: 0 });
  assert.match(bumped, /version = "9\.9\.9"/);
});

test("a release must be a newer plain version", () => {
  const current = parseVersion("0.1.2");
  assert.ok(isNewer(parseVersion("0.1.3"), current));
  assert.ok(isNewer(parseVersion("1.0.0"), current));
  assert.ok(!isNewer(parseVersion("0.1.2"), current));
  assert.ok(!isNewer(parseVersion("0.0.9"), current));
  assert.throws(() => parseVersion("v0.1.3"));
  assert.throws(() => parseVersion("0.2.0-beta.1"));
});

test("the push goes to the remote for the manifest's repository", () => {
  const remotes = [
    "origin\thttps://github.com/toommyliu/mira.git (fetch)",
    "fork\tgit@github.com:someone/mira.git (push)",
  ].join("\n");
  assert.equal(remoteFor(remotes, { owner: "someone", name: "mira" }), "fork");
  assert.equal(remoteFor(remotes, { owner: "toommyliu", name: "mira" }), "origin");
  assert.throws(() => remoteFor(remotes, { owner: "someone", name: "else" }));
});

test("the body is the condensed notes, then the full changelog in a disclosure", () => {
  const changes = parseChanges(
    [
      "a1b2c3d4e5\x1ffeat: show updates in the sidebar\x1fLonger body\x1e",
      "f6e5d4c3b2\x1fchore: release 0.1.2\x1f\x1e",
      "0011223344\x1ffix: stop the spinner outgrowing its icon\x1f\x1e",
    ].join("\n"),
  );
  assert.deepEqual(
    changes.map((change) => change.subject),
    ["feat: show updates in the sidebar", "fix: stop the spinner outgrowing its icon"],
  );
  assert.equal(parseChanges("5566778899\x1fchore: release the old updater\x1f\x1e").length, 1);
  assert.equal(
    releaseBody("### New\n- **Updates in the sidebar.** Click to download.\n", changes),
    [
      "### New",
      "- **Updates in the sidebar.** Click to download.",
      "",
      "<details>",
      "<summary>Full changelog (2 changes)</summary>",
      "",
      "- feat: show updates in the sidebar (a1b2c3d4)",
      "- fix: stop the spinner outgrowing its icon (00112233)",
      "",
      "</details>",
      "",
    ].join("\n"),
  );
});

test("notes are short bullets under New, then Bugfixes and improvements", () => {
  const fixes = "### Bugfixes and improvements\n- Fixes a crash.";
  const notes = `### New\n- **Sidebar updates.** Click to download.\n- Scripts can follow tabs.\n${fixes}`;
  assert.equal(
    checkNotes(`\n${notes.replace("\n###", "\n\n\n###")}\n`),
    notes.replace("\n### Bugfixes", "\n\n### Bugfixes"),
  );
  assert.equal(checkNotes(fixes), fixes);
  assert.throws(() => checkNotes(""));
  assert.throws(() => checkNotes("- Fixes a crash."));
  assert.throws(() => checkNotes("### New"));
  assert.throws(() => checkNotes(`### New\n${fixes}`));
  assert.throws(() => checkNotes(`${fixes}\n### New\n- A feature.`));
  assert.throws(() => checkNotes("### Bug fixes\n- Fixes a crash."));
  assert.throws(() => checkNotes("### New\nUpdates in the sidebar."));
  assert.throws(() => checkNotes("### New\n- **Sidebar updates** Click to download."));
  assert.throws(() => checkNotes("### New\n- Fixes a crash"));
  assert.throws(() => checkNotes("### New\n- **Sidebar updates.** Click to download"));
  assert.throws(() => checkNotes(`### New\n- ${"a".repeat(117)}.`));
  assert.equal(checkNotes(`### New\n- ${"a".repeat(116)}.`).split("\n")[1]?.length, 119);
  assert.throws(() => checkNotes("### New\n- Mira opens faster."), /app's name/);
  assert.throws(
    () => checkNotes("### New\n- The picker keeps the hue when you pick white."),
    /you/,
  );
  assert.throws(() => checkNotes("### New\n- Your scripts start faster."), /you/);
  assert.equal(checkNotes("### New\n- Admiral skins load."), "### New\n- Admiral skins load.");
});

test("a release adds its notes above the previous one in the docs changelog", () => {
  const changelog = [
    "---",
    "title: Changelog",
    "---",
    "",
    "## 0.1.2",
    "",
    "Initial release.",
    "",
  ].join("\n");
  const notes = checkNotes(
    "### New\n- Scripts can follow tabs.\n### Bugfixes and improvements\n- Fixes a crash.",
  );
  const release = {
    slug: "toommyliu/mira",
    version: "0.2.0",
    date: new Date("2026-12-05T01:17:29Z"),
    notes,
  };
  assert.equal(
    withRelease(changelog, release),
    [
      "---",
      "title: Changelog",
      "---",
      "",
      "## 0.2.0",
      "",
      "December 5, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.2.0)",
      "",
      "### New",
      "",
      "- Scripts can follow tabs.",
      "",
      "### Bugfixes and improvements",
      "",
      "- Fixes a crash.",
      "",
      "## 0.1.2",
      "",
      "Initial release.",
      "",
    ].join("\n"),
  );
});

test("the root changelog is the docs changelog under a heading instead of frontmatter", () => {
  const docs = [
    "---",
    "title: Changelog",
    "contentsDepth: 2",
    "---",
    "",
    "## 0.1.2",
    "",
    "- Fixes a crash.",
    "",
  ].join("\n");
  assert.equal(
    rootChangelog(docs),
    [
      "<!-- Generated from packages/docs/src/content/docs/changelog.md by pnpm gen:changelog -->",
      "",
      "# Changelog",
      "",
      "## 0.1.2",
      "",
      "- Fixes a crash.",
      "",
    ].join("\n"),
  );
});

test("a publish bumps a newer version, resumes its own release commit, and refuses the rest", () => {
  const v = parseVersion;
  assert.equal(plan(v("0.1.8"), v("0.1.7"), "fix: something", "v0.1.7"), "bump");
  assert.equal(plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.8", "v0.1.7"), "resume");
  assert.equal(plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.8", "v0.1.8"), "resume");
  assert.equal(plan(v("0.1.0"), v("0.0.9"), "fix: something", null), "bump");
  assert.throws(() => plan(v("0.1.8"), v("0.1.8"), "fix: something", "v0.1.7"));
  assert.throws(() => plan(v("0.1.7"), v("0.1.7"), "chore: release 0.1.7", "v0.1.9"));
  assert.throws(() => plan(v("0.1.8"), v("0.1.7"), "fix: something", "v0.2.0"));
  assert.throws(() => plan(v("0.1.7"), v("0.1.6"), "fix: something", "v0.1.7"));
});

test("the nightly title uses the build number and UTC date from its version", () => {
  assert.equal(nightlyTitle("0.4.1-nightly.20261205.96"), "Mira Nightly #96 · Dec 5, 2026");
});

test("a nightly diffs from the newest release and waits six hours unless a stable came out since", () => {
  const base = parseVersion("0.2.9");
  const created = "2026-11-27T23:30:00-08:00";
  const now = Date.parse(created);
  const release = (tag_name: string, hoursAgo: number | null, target_commitish = "abc") => ({
    tag_name,
    published_at: hoursAgo === null ? null : new Date(now - hoursAgo * 3600_000).toISOString(),
    prerelease: tag_name.includes("-nightly."),
    draft: hoursAgo === null,
    target_commitish,
  });
  const plan = (releases: Parameters<typeof history>[0], run = "42") =>
    planNightly(base, created, run, history(releases, "abc"), now);
  const version = "0.2.10-nightly.20261128.42";
  const stable = release("v0.2.9", 30);
  const latest = release("v0.2.10-nightly.20261127.40", 6);
  const older = release("v0.2.10-nightly.20261126.30", 20);

  assert.deepEqual(plan([stable]), { version, previous: "v0.2.9" });
  assert.deepEqual(plan([older, latest, stable]), { version, previous: latest.tag_name });
  assert.deepEqual(plan([release(latest.tag_name, 5), stable]), {
    skip: "Nightly cooldown until 2026-11-28T08:30:00.000Z.",
  });

  const cut = release("v0.2.9-nightly.20261127.40", 3);
  assert.deepEqual(plan([release("v0.2.9", 1), cut]), { version, previous: cut.tag_name });
  assert.deepEqual(plan([release("v0.2.9", 3), cut]), {
    skip: "Nightly cooldown until 2026-11-28T10:30:00.000Z.",
  });

  const draft = release("v0.2.10-nightly.20261128.41", null);
  assert.deepEqual(plan([draft, stable], "43"), {
    version: "0.2.10-nightly.20261128.41",
    previous: "v0.2.9",
  });
  assert.deepEqual(plan([release(draft.tag_name, null, "def"), stable]), {
    version,
    previous: "v0.2.9",
  });
  assert.throws(() => plan([], "042"));
});

test("nightlies reuse notices only from CI on the selected main commit", (t) => {
  const repo = mkdtempSync(join(tmpdir(), "mira-nightly-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  mkdirSync(join(repo, "scripts"));
  for (const script of ["nightly.ts", "release.ts"]) {
    copyFileSync(new URL(script, import.meta.url), join(repo, "scripts", script));
  }
  const git = (...args: string[]) =>
    execFileSync(
      "git",
      [
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "user.name=CI",
        "-c",
        "user.email=ci@example.org",
        ...args,
      ],
      { cwd: repo, encoding: "utf8" },
    ).trim();
  git("init", "--quiet", "-b", "main");
  git("remote", "add", "origin", ".");
  writeFileSync(join(repo, "Cargo.toml"), manifest);
  git("add", "Cargo.toml");
  git("commit", "--quiet", "-m", "feat: add updates");
  const green = git("rev-parse", "HEAD");
  writeFileSync(
    join(repo, "gh"),
    `#!/bin/sh
case "$*" in
  "run list "*"--commit $GREEN_SHA "*) echo '[{"databaseId":17,"conclusion":"success","status":"completed"}]' ;;
  "run list "*) echo '[]' ;;
  "api "*/releases?page=*) echo '[]' ;;
  "api "*/actions/runs/*) echo '2026-11-28T00:00:00Z' ;;
  *) exit 1 ;;
esac
`,
    { mode: 0o755 },
  );
  const output = join(repo, "output");
  const summary = join(repo, "summary");
  function check(event: string, sha: string) {
    writeFileSync(output, "");
    writeFileSync(summary, "");
    execFileSync(process.execPath, ["scripts/nightly.ts", "check"], {
      cwd: repo,
      env: {
        ...process.env,
        PATH: `${repo}:${process.env.PATH}`,
        GREEN_SHA: green,
        GITHUB_EVENT_NAME: event,
        GITHUB_REPOSITORY: "owner/mira",
        GITHUB_REF_NAME: "main",
        GITHUB_SHA: git("rev-parse", "HEAD"),
        NIGHTLY_SHA: sha,
        GITHUB_RUN_ID: "42",
        GITHUB_RUN_NUMBER: "42",
        GITHUB_OUTPUT: output,
        GITHUB_STEP_SUMMARY: summary,
      },
    });
    return readFileSync(output, "utf8");
  }

  mkdirSync(join(repo, "skua/vendor/Skua"), { recursive: true });
  const notice = join(repo, "skua/runner-notice.txt");
  writeFileSync(notice, "Private test build. Do not distribute.");
  assert.equal(check("schedule", green), "ready=false\n");
  assert.match(readFileSync(summary, "utf8"), /not been cleared/);
  for (const argv of [
    ["scripts/nightly.ts", "publish"],
    ["scripts/release.ts", "publish", "0.6.0", "--notes", "notes.md"],
    ["scripts/release.ts", "ci", "0.6.0", "--notes", "notes.md"],
  ]) {
    const result = spawnSync(process.execPath, argv, {
      cwd: repo,
      encoding: "utf8",
      env: {
        PATH: repo,
        GITHUB_ACTIONS: "true",
        GITHUB_REPOSITORY: "owner/mira",
        GITHUB_EVENT_NAME: "schedule",
        NIGHTLY_SHA: green,
      },
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /not been cleared/);
  }
  writeFileSync(notice, "Skua {skua}");
  writeFileSync(join(repo, "skua/vendor/Skua/COMMIT"), "fixture");
  assert.equal(check("workflow_run", green), "ready=true\nlicense_run=17\n");
  writeFileSync(join(repo, "Cargo.toml"), withVersion(manifest, "0.1.3"));
  git("commit", "--quiet", "-am", "chore: release 0.1.3");
  assert.equal(check("workflow_run", green), "ready=false\n");
  assert.match(
    readFileSync(summary, "utf8"),
    new RegExp(`${green.slice(0, 8)}.*main no longer points to this commit`),
  );
  assert.equal(check("schedule", git("rev-parse", "HEAD")), "ready=true\nlicense_run=\n");
});

test("both apps must carry the cleared runner before a stable push or nightly upload", (t) => {
  const repo = mkdtempSync(join(tmpdir(), "mira-assets-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  mkdirSync(join(repo, "scripts"));
  copyFileSync(new URL("release.ts", import.meta.url), join(repo, "scripts/release.ts"));
  mkdirSync(join(repo, "skua/vendor/Skua"), { recursive: true });
  writeFileSync(join(repo, "skua/vendor/Skua/COMMIT"), "fixture");
  writeFileSync(join(repo, "skua/runner-notice.txt"), "Skua {skua}\n");
  const command = (name: string, body: string) =>
    writeFileSync(join(repo, name), `#!/bin/sh\nset -eu\n${body}\n`, { mode: 0o755 });
  command("scripts/package-app", "exit 0");
  command("codesign", "exit 0");
  command("plutil", 'echo "$VERSION"');
  command("scripts/smoke-skua", `printf '{"build":"%s+abc"}' "$VERSION"`);
  command("git", 'echo "$*" >> actions');
  command("gh", 'echo "$*" >> actions');
  const unpack = `
    notices="$folder/Mira.app/Contents/Resources/skua/notices"
    /bin/mkdir -p "$notices"
    echo "$notice" > "$notices/README.txt"
  `;
  command("ditto", "folder=$4; notice=$ZIP\n" + unpack);
  command(
    "hdiutil",
    'if [ "$1" = detach ]; then /bin/rm -rf "$2/Mira.app"; exit; fi\nfolder=$5; notice=$DMG\n' +
      unpack,
  );
  const actions = join(repo, "actions");
  for (const kind of ["stable", "nightly"]) {
    const version = kind === "stable" ? "0.6.0" : "0.6.0-nightly.20261211.1";
    function publish(zip: string, dmg: string) {
      writeFileSync(actions, "");
      return spawnSync(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `
        import { publishAssets } from "./scripts/release.ts";
        await publishAssets("owner/mira", "abc", process.env.VERSION, "notes", null,
          { kind: "${kind}", remote: "origin", branch: "main" });
      `,
        ],
        { cwd: repo, encoding: "utf8", env: { PATH: repo, VERSION: version, ZIP: zip, DMG: dmg } },
      );
    }
    const cleared = "Skua fixture";
    for (const asset of ["zip", "dmg"]) {
      const result =
        asset === "zip"
          ? publish("Do not distribute.", cleared)
          : publish(cleared, "Do not distribute.");
      assert.equal(result.status, 1);
      assert.match(result.stderr, /Unexpected Skua distribution notice/);
      assert.equal(readFileSync(actions, "utf8"), "");
    }
    const result = publish(cleared, cleared);
    assert.equal(result.status, 0, result.stderr);
    const log = readFileSync(actions, "utf8");
    assert.equal(log.startsWith("push "), kind === "stable");
    assert.match(log, /release create .*Mira\.dmg .*Mira\.zip\n$/);
  }
});
