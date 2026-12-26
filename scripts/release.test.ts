import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { hash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { history, planNightly } from "./nightly.ts";

import {
  changelog,
  checkNotes,
  isNewer,
  manifestRepository,
  manifestVersion,
  nightlyTitle,
  parseChanges,
  parseVersion,
  plan,
  remoteFor,
  rootChangelog,
  withRelease,
  withVersion,
  withoutReverts,
} from "./release.ts";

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

test("the full changelog lists each change in a disclosure", () => {
  const changes = parseChanges(
    [
      "a1b2c3d4e5\x1ffeat: show updates in the sidebar\x1fLonger body\x1e",
      "f6e5d4c3b2\x1fchore: release 0.1.2\x1f\x1e",
      "e4a5d4c3b2\x1fchore: release 0.1.3 (#42)\x1f\x1e",
      "0011223344\x1ffix: stop the spinner outgrowing its icon\x1f\x1e",
    ].join("\n"),
  );
  assert.deepEqual(
    changes.map((change) => change.subject),
    ["feat: show updates in the sidebar", "fix: stop the spinner outgrowing its icon"],
  );
  assert.equal(parseChanges("5566778899\x1fchore: release the old updater\x1f\x1e").length, 1);
  assert.equal(
    changelog(changes),
    [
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

test("notes are short bullets under Breaking changes, New, then Bugfixes and improvements", () => {
  const breaking = "### Breaking changes\n- Faction.id is removed in favor of factionId.";
  const fixes = "### Bugfixes and improvements\n- Fixes a crash.";
  const notes = `### New\n- **Sidebar updates.** Click to download.\n- Scripts can follow tabs.\n${fixes}`;
  assert.equal(
    checkNotes(`\n${notes.replace("\n###", "\n\n\n###")}\n`),
    notes.replace("\n### Bugfixes", "\n\n### Bugfixes"),
  );
  assert.equal(checkNotes(fixes), fixes);
  assert.equal(checkNotes(`${breaking}\n${fixes}`), `${breaking}\n\n${fixes}`);
  assert.equal(checkNotes(`${breaking}\n${notes}`).split("\n")[3], "### New");
  assert.throws(
    () => checkNotes(`### New\n- Scripts can follow tabs.\n${breaking}`),
    /Sections are/,
  );
  assert.throws(
    () => checkNotes("### Breaking changes\n- **Faction.id is removed.** Use factionId."),
    /Only ### New notes lead with bold/,
  );
  assert.throws(
    () => checkNotes("### Bugfixes and improvements\n- **Background tabs.** They run at 8 FPS."),
    /Only ### New notes lead with bold/,
  );
  assert.throws(() => checkNotes(""));
  assert.throws(() => checkNotes("- Fixes a crash."));
  assert.throws(() => checkNotes("### New"));
  assert.throws(() => checkNotes(`### New\n${fixes}`));
  assert.throws(() => checkNotes("### Bug fixes\n- Fixes a crash."));
  assert.throws(() => checkNotes("### New\nUpdates in the sidebar."));
  assert.throws(() => checkNotes("### New\n- **Sidebar updates** Click to download."));
  assert.throws(() => checkNotes("### New\n- Fixes a crash"));
  assert.throws(() => checkNotes("### New\n- **Sidebar updates.** Click to download"));
  assert.throws(() => checkNotes("### New\n- Fixes a crash. Admiral skins load."));
  assert.throws(() =>
    checkNotes("### New\n- **Sidebar updates.** Click to download. Then install."),
  );
  assert.equal(
    checkNotes("### New\n- Fs.readJson reads v1.2 files."),
    "### New\n- Fs.readJson reads v1.2 files.",
  );
  assert.throws(() => checkNotes(`### New\n- ${"a".repeat(117)}.`));
  assert.equal(checkNotes(`### New\n- ${"a".repeat(116)}.`).split("\n")[1]?.length, 119);
  assert.throws(() => checkNotes("### New\n- Mira opens faster."), /app's name/);
  assert.throws(
    () => checkNotes("### New\n- The picker keeps the hue when you pick white."),
    /you/,
  );
  assert.throws(() => checkNotes("### New\n- Your scripts start faster."), /you/);
  assert.equal(checkNotes("### New\n- Admiral skins load."), "### New\n- Admiral skins load.");
  const ruffle = "### Bugfixes and improvements\n- Ruffle is updated for better performance.";
  assert.equal(checkNotes(ruffle), ruffle);
  assert.throws(() => checkNotes(ruffle.replace("for better performance", "to its latest build")));
});

test("a change reverted before the release pairs with its revert", () => {
  const changes = parseChanges(
    [
      'h8\x1fReapply "feat!: remove Faction.id" (#18)\x1f\x1e',
      'e5\x1fRevert "Revert "fix: keep tabs sharp"" (#16)\x1f\x1e',
      'd4\x1fRevert "feat: read large text files in UTF-8 chunks" (#14)\x1f\x1e',
      'c3\x1fRevert "fix: keep tabs sharp" (#13)\x1f\x1e',
      'i9\x1fRevert "feat!: remove Faction.id"\x1f\x1e',
      'b2\x1fRevert "fix: retry failed logins (#2)"\x1f\x1e',
      "g7\x1ffix: retry failed logins (#12)\x1f\x1e",
      "a1\x1ffeat: read large text files in UTF-8 chunks (#10)\x1f\x1e",
      "j0\x1ffeat!: remove Faction.id (#11)\x1f\x1e",
      "f6\x1ffix: keep tabs sharp (#9)\x1f\x1e",
    ].join("\n"),
  );
  const { kept, reverted } = withoutReverts(changes);
  assert.deepEqual(
    kept.map((change) => change.sha),
    ["b2", "g7", "j0", "f6"],
  );
  assert.deepEqual(
    reverted.map(({ original, revert }) => [original.sha, revert.sha]),
    [
      ["i9", "h8"],
      ["c3", "e5"],
      ["a1", "d4"],
    ],
  );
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
      "<!-- Each release writes its notes here and to packages/docs/src/content/docs/changelog.md. Pull requests don't edit either file. -->",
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
  assert.equal(plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.8 (#42)", "v0.1.7"), "resume");
  assert.throws(() => plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.9 (#42)", "v0.1.7"));
  assert.equal(plan(v("0.1.8"), v("0.1.7"), "fix: something", "v0.1.7"), "bump");
  assert.equal(plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.8", "v0.1.7"), "resume");
  assert.throws(
    () => plan(v("0.1.8"), v("0.1.8"), "chore: release 0.1.8", "v0.1.8"),
    /already published/,
  );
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

test("release nightly dispatches the default branch without stable release inputs", (t) => {
  const repo = mkdtempSync(join(tmpdir(), "mira-dispatch-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  mkdirSync(join(repo, "scripts"));
  copyFileSync(new URL("release.ts", import.meta.url), join(repo, "scripts/release.ts"));
  writeFileSync(join(repo, "Cargo.toml"), manifest);
  writeFileSync(
    join(repo, "gh"),
    `#!/bin/sh
case "$*" in
  "api repos/toommyliu/mira --jq .default_branch") echo trunk ;;
  "workflow run "*) echo "$*" > dispatch ;;
  *) exit 1 ;;
esac
`,
    { mode: 0o755 },
  );
  execFileSync(process.execPath, ["scripts/release.ts", "nightly"], {
    cwd: repo,
    env: { ...process.env, PATH: repo },
  });
  assert.equal(
    readFileSync(join(repo, "dispatch"), "utf8").trim(),
    "workflow run release.yml --repo toommyliu/mira --ref trunk -f channel=nightly",
  );
});

test("manual nightlies skip only the cooldown and reuse the same CI checks as automatic runs", (t) => {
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
  git("commit", "--quiet", "--allow-empty", "-m", "chore: start");
  git("tag", "v0.1.3-nightly.20261127.40");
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
  "api "*/releases?page=*) echo "$RELEASES" ;;
  "api "*/actions/runs/*) echo '2026-11-28T00:00:00Z' ;;
  *) exit 1 ;;
esac
`,
    { mode: 0o755 },
  );
  const output = join(repo, "output");
  const summary = join(repo, "summary");
  function check(event: string, sha: string, env: Record<string, string> = {}) {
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
        RELEASES: "[]",
        ...env,
      },
    });
    return readFileSync(output, "utf8");
  }

  assert.equal(check("workflow_run", green), "ready=true\nlicense_run=17\n");
  writeFileSync(join(repo, "Cargo.toml"), withVersion(manifest, "0.1.3"));
  const docs = "packages/docs/src/content/docs";
  mkdirSync(join(repo, docs), { recursive: true });
  writeFileSync(join(repo, docs, "changelog.md"), "### New");
  writeFileSync(join(repo, "CHANGELOG.md"), "# Changelog");
  writeFileSync(join(repo, "Cargo.lock"), "version = 4");
  git("add", "Cargo.lock", "CHANGELOG.md", docs);
  git("commit", "--quiet", "-am", "chore: release 0.1.3");
  assert.equal(check("workflow_run", green), "ready=false\n");
  assert.match(
    readFileSync(summary, "utf8"),
    new RegExp(`${green.slice(0, 8)}.*main no longer points to this commit`),
  );
  const head = git("rev-parse", "HEAD");
  assert.equal(check("schedule", head), "ready=true\nlicense_run=\n");
  assert.throws(() => check("workflow_dispatch", green), { status: 1 });
  assert.match(readFileSync(summary, "utf8"), /main no longer points to this commit/);
  assert.throws(() => check("workflow_dispatch", head, { GREEN_SHA: "" }), { status: 1 });
  assert.match(readFileSync(summary, "utf8"), /No push CI run/);

  const justPublished = (tag: string) =>
    JSON.stringify([
      { tag_name: tag, draft: false, prerelease: true, published_at: new Date().toISOString() },
    ]);
  const recent = { RELEASES: justPublished("v0.1.3-nightly.20261127.40") };
  assert.equal(check("schedule", head, recent), "ready=false\n");
  assert.match(readFileSync(summary, "utf8"), /Nightly cooldown until/);
  assert.equal(check("workflow_run", head, recent), "ready=false\n");
  assert.equal(check("workflow_dispatch", head, recent), "ready=true\nlicense_run=\n");

  git("tag", "v0.1.3-nightly.20261128.41");
  const shipped = { RELEASES: justPublished("v0.1.3-nightly.20261128.41") };
  assert.equal(check("workflow_dispatch", head, shipped), "ready=false\n");
  assert.match(
    readFileSync(summary, "utf8"),
    /Already published as v0\.1\.3-nightly\.20261128\.41/,
  );

  writeFileSync(join(repo, "main.rs"), "fn main() {}");
  git("add", "main.rs");
  git("commit", "--quiet", "-m", "chore: release 0.1.4");
  const changed = git("rev-parse", "HEAD");
  assert.equal(check("schedule", changed, { GREEN_SHA: head }), "ready=false\n");
  assert.match(readFileSync(summary, "utf8"), /No push CI run/);
});

test("a stable release reuses its squash after a failed build and rejects a different tree", (t) => {
  const repo = mkdtempSync(join(tmpdir(), "mira-squash-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const env = { HOME: repo, PATH: `${repo}:/usr/bin:/bin`, GIT_ALLOW_PROTOCOL: "file" };
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: repo, env, encoding: "utf8" }).trim();
  const command = (name: string, body: string) =>
    writeFileSync(join(repo, name), `#!/bin/sh\nset -eu\n${body}\n`, { mode: 0o755 });
  mkdirSync(join(repo, "scripts"));
  copyFileSync(new URL("release.ts", import.meta.url), join(repo, "scripts/release.ts"));
  mkdirSync(join(repo, "packages/docs/src/content/docs"), { recursive: true });
  writeFileSync(join(repo, "packages/docs/src/content/docs/changelog.md"), "## 0.1.2\n");
  writeFileSync(join(repo, "Cargo.toml"), manifest);
  writeFileSync(join(repo, "Cargo.lock"), "");
  writeFileSync(join(repo, "CHANGELOG.md"), "");
  git("init", "-q", "-b", "main");
  git("config", "user.name", "CI");
  git("config", "user.email", "ci@example.org");
  git("remote", "add", "origin", ".");
  git("add", ".");
  git("commit", "-qm", "feat: add updates");
  const tip = git("rev-parse", "HEAD");

  mkdirSync(join(repo, "skua"));
  writeFileSync(join(repo, "skua/runtime.json"), JSON.stringify({ version: "10.0.16" }));
  writeFileSync(join(repo, "notes"), "### New\n- Updates are available.\n");
  // Keep the formatted changelog identical if a retry crosses midnight UTC.
  command("pnpm", 'echo "## 0.1.3" > "$3"');
  command("cargo", "exit 0");
  command("scripts/package-app", 'git log -1 --format="build %H" >> actions; exit 1');
  command(
    "git",
    `
    if [ "$*" = "remote -v" ]; then echo 'origin https://github.com/toommyliu/mira.git'
    else exec /usr/bin/git "$@"; fi
  `,
  );
  command(
    "gh",
    `
    for field do
      case "$field" in
        base=*) base=\${field#base=} ;;
        head=*) head=\${field#head=} ;;
        sha=*) sha=\${field#sha=} ;;
        commit_title=*) title=\${field#commit_title=} ;;
      esac
    done
    case "$*" in
      "api repos/toommyliu/mira --jq .default_branch") echo main ;;
      "api repos/toommyliu/mira/releases/latest "*) exit 0 ;;
      "release view "*) echo 'release not found' >&2; exit 1 ;;
      "api repos/toommyliu/mira/pulls?base="*) if [ -f pull ]; then cat pull; else echo '[]'; fi ;;
      "api -X POST repos/toommyliu/mira/pulls "*)
        echo create >> actions
        test "$(git rev-parse "refs/heads/$base")" = "$TIP"
        test "$(git rev-parse "refs/heads/$head")" = "$(git rev-parse HEAD)"
        echo "$base" > base
        echo 42 ;;
      "api -X PUT repos/toommyliu/mira/pulls/42/merge "*"merge_method=squash "*)
        echo squash >> actions
        test "$sha" = "$(git rev-parse HEAD)"
        tree=$(git rev-parse "$sha^{tree}")
        if [ "$WRONG_TREE" = true ]; then tree=$(git rev-parse main^{tree}); fi
        merged=$(git commit-tree "$tree" -p "$TIP" -m "$title")
        git update-ref "refs/heads/$(cat base)" "$merged" "$TIP"
        printf '[{"number":42,"head":"%s","sha":"%s"}]' "$sha" "$merged" > pull
        echo "$merged" ;;
      "api -X POST graphql "*) echo "verify $sha" >> actions; echo true ;;
      *) exit 1 ;;
    esac
  `,
  );

  const actions = join(repo, "actions");
  function release(tree: "proposed" | "wrong" = "proposed") {
    writeFileSync(actions, "");
    git("checkout", "-q", "--detach", "main");
    const result = spawnSync(
      process.execPath,
      ["scripts/release.ts", "ci", "0.1.3", "--notes", "notes"],
      {
        cwd: repo,
        encoding: "utf8",
        env: { ...env, GITHUB_ACTIONS: "true", TIP: tip, WRONG_TREE: String(tree === "wrong") },
      },
    );
    assert.equal(result.status, 1, result.stderr);
    assert.equal(
      git("for-each-ref", "--format=%(objectname) %(refname)", "refs/heads"),
      `${tip} refs/heads/main`,
    );
    return result.stderr;
  }

  release();
  const sha = git("rev-parse", "HEAD");
  assert.equal(git("show", "-s", "--format=%P %s", sha), `${tip} chore: release 0.1.3 (#42)`);
  assert.equal(readFileSync(actions, "utf8"), `create\nsquash\nverify ${sha}\nbuild ${sha}\n`);

  release();
  assert.equal(readFileSync(actions, "utf8"), `verify ${sha}\nbuild ${sha}\n`);

  rmSync(join(repo, "pull"));
  assert.match(release("wrong"), /Unexpected squash commit/);
  assert.equal(readFileSync(actions, "utf8"), "create\nsquash\n");
});

test("stable and nightly releases ship the pinned runtime, matching runners and verified deltas", (t) => {
  const repo = mkdtempSync(join(tmpdir(), "mira-assets-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  mkdirSync(join(repo, "scripts"));
  copyFileSync(new URL("release.ts", import.meta.url), join(repo, "scripts/release.ts"));
  mkdirSync(join(repo, "skua"));
  writeFileSync(join(repo, "skua/runtime.json"), JSON.stringify({ version: "10.0.16" }));
  const command = (name: string, body: string) =>
    writeFileSync(join(repo, name), `#!/bin/sh\nset -eu\n${body}\n`, { mode: 0o755 });
  for (const name of ["scripts/package-app", "codesign", "hdiutil"]) {
    command(name, "exit 0");
  }
  command("plutil", 'case "$*" in */previous/*) echo "$BASE" ;; *) echo "$VERSION" ;; esac');
  command(
    "ditto",
    `
    /bin/mkdir -p "$4/Mira.app/Contents/MacOS"
    case "$4:$STALE" in
      */previous:missing) exit 0 ;;
      */previous:different) echo older > "$4/Mira.app/Contents/MacOS/BinaryDelta"; exit 0 ;;
    esac
    /bin/cp BinaryDelta "$4/Mira.app/Contents/MacOS/"
  `,
  );
  command(
    "BinaryDelta",
    `
    case "$1" in
      create) echo patch > "$5" ;;
      apply) test "$STALE" != patch ;;
      *) exit 1 ;;
    esac
  `,
  );
  command("diff", "exit 0");
  command(
    "scripts/smoke-skua",
    `test "$2" = "$PWD/target/releases/$VERSION/dotnet-runtime-10.0.16-osx-arm64.tar.gz"
case "$1" in *"$STALE"*) sha=old ;; *) sha=abc ;; esac\nprintf '{"build":"%s+%s"}' "$VERSION" "$sha"`,
  );
  command("git", 'case "$1" in ls-remote) echo "$TAG_SHA" ;; *) echo "$*" >> actions ;; esac');
  command(
    "gh",
    `
    if [ "$*" = "api repos/owner/mira/releases/42" ]; then
      if [ -f published ]; then
        test "$STALE" != unreachable
        echo "$PUBLISHED"
      else
        echo "$DRAFT"
      fi
      exit 0
    fi
    echo "$*" >> actions
    case "$*" in
      "api repos/owner/mira/releases "*) /bin/cat > request; echo 42 ;;
      "api repos/owner/mira/releases/42 -X PATCH "*) /bin/cat > update ;;
      "release upload "*) test "$STALE" != interrupted ;;
      "release edit "*)
        test -s "$GITHUB_OUTPUT"
        echo done > published
        case "$STALE" in lost|unreachable) exit 1 ;; esac ;;
    esac
  `,
  );
  const actions = join(repo, "actions");
  for (const kind of ["stable", "nightly"]) {
    const version = kind === "stable" ? "0.6.0" : "0.6.0-nightly.20261211.1";
    const base = kind === "stable" ? "0.5.5" : "0.5.6-nightly.20261210.99";
    const out = join(repo, "target/releases", version);
    mkdirSync(out, { recursive: true });
    const runtime = "dotnet-runtime-10.0.16-osx-arm64.tar.gz";
    const delta = `Mira-from-${base}.delta`;
    const files = { "Mira.dmg": "disk image", "Mira.zip": "full archive", [runtime]: "runtime" };
    for (const [name, bytes] of Object.entries(files)) writeFileSync(join(out, name), bytes);
    const output = join(repo, "output");
    function publish(stale: string, existing: { draft: boolean; assets: string[] } | null = null) {
      const nightly = kind === "nightly";
      const target = nightly || (existing && !existing.draft) ? "abc" : "parent";
      const uploaded: Record<string, string> = { ...files };
      if (!["missing", "different", "patch"].includes(stale)) uploaded[delta] = "patch\n";
      if (stale === "corrupt") uploaded["Mira.dmg"] = "wrong bytes";
      const draft = {
        id: 42,
        tag_name: `v${version}`,
        draft: true,
        prerelease: nightly,
        target_commitish: target,
        assets: Object.entries(uploaded).map(([name, bytes]) => ({
          name,
          state: "uploaded",
          digest: "sha256:" + hash("sha256", bytes),
        })),
      };
      const current = existing && {
        id: draft.id,
        author: "github-actions[bot]",
        draft: existing.draft,
        target,
        prerelease: nightly,
        assets: existing.assets,
      };
      rmSync(join(repo, "published"), { force: true });
      writeFileSync(output, "");
      writeFileSync(actions, "");
      return spawnSync(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `
        import { publishAssets } from "./scripts/release.ts";
        await publishAssets("owner/mira", "abc", process.env.VERSION, "notes",
          ${JSON.stringify(current)},
          { kind: "${kind}", remote: "origin", branch: "main", base: "parent", step: "bump", previous: "v" + process.env.BASE });
      `,
        ],
        {
          cwd: repo,
          encoding: "utf8",
          env: {
            PATH: repo,
            VERSION: version,
            BASE: base,
            STALE: stale,
            DRAFT: JSON.stringify(draft),
            PUBLISHED: JSON.stringify({ ...draft, draft: false, target_commitish: "abc" }),
            GITHUB_OUTPUT: output,
            TAG_SHA: stale === "taken" ? "other" : "",
          },
        },
      );
    }
    const collision = publish("taken");
    assert.equal(collision.status, 1);
    assert.match(collision.stderr, /points to another commit/);
    assert.equal(readFileSync(actions, "utf8"), "");

    for (const asset of ["mira-zip-", "mira-dmg-"]) {
      const result = publish(asset);
      assert.equal(result.status, 1);
      assert.match(result.stderr, /Wrong Skua build/);
      assert.equal(readFileSync(actions, "utf8"), "");
    }
    for (const problem of ["missing", "different", "patch"]) {
      const fallback = publish(problem);
      assert.equal(fallback.status, 0, fallback.stderr);
      assert.match(
        readFileSync(actions, "utf8"),
        /release upload .*Mira\.dmg .*Mira\.zip .*dotnet-runtime-10\.0\.16-osx-arm64\.tar\.gz\n(?:push .*\n)?release edit .*--target abc --draft=false/,
      );
    }
    const result = publish("no stale runner");
    assert.equal(result.status, 0, result.stderr);
    const log = readFileSync(actions, "utf8");
    assert.ok(log.startsWith(`release download v${base} `));
    assert.equal(log.includes("\npush "), kind === "stable");
    const request = JSON.parse(readFileSync(join(repo, "request"), "utf8"));
    assert.equal(request.draft, true);
    assert.equal(request.prerelease, kind === "nightly");
    assert.equal(request.target_commitish, kind === "nightly" ? "abc" : "parent");
    assert.ok(log.includes(`/${delta}\n`));
    assert.match(log, /release edit .*--target abc --draft=false/);
    const verification = readFileSync(output, "utf8");
    const released = JSON.parse(verification.trim().slice("release=".length));
    assert.equal(released.tag, `v${version}`);
    assert.equal(released.sha, "abc");
    assert.deepEqual(
      Object.keys(released.assets).sort(),
      ["Mira.dmg", "Mira.zip", runtime, delta].sort(),
    );

    for (const problem of ["interrupted", "corrupt"]) {
      const failed = publish(problem);
      assert.equal(failed.status, 1);
      const failedLog = readFileSync(actions, "utf8");
      assert.doesNotMatch(failedLog, /release edit|push /);
      assert.match(failedLog, /DELETE .*releases\/42/);
      assert.equal(readFileSync(output, "utf8"), "");
    }

    const retry = publish("patch", { draft: true, assets: ["Mira.zip", delta] });
    assert.equal(retry.status, 0, retry.stderr);
    const actionsAfterRetry = readFileSync(actions, "utf8");
    assert.match(
      actionsAfterRetry,
      /release upload .*Mira\.dmg .*Mira\.zip .*dotnet-runtime-10\.0\.16-osx-arm64\.tar\.gz\n/,
    );
    assert.ok(actionsAfterRetry.includes(`release delete-asset v${version} ${delta} `));
    if (kind === "stable") {
      assert.match(actionsAfterRetry, /PATCH .*\npush .*\nrelease edit .*--draft=false/);
      assert.deepEqual(JSON.parse(readFileSync(join(repo, "update"), "utf8")), {
        tag_name: `v${version}`,
        body: "notes",
      });
    } else {
      assert.match(actionsAfterRetry, /delete-asset .*\nrelease edit .*--draft=false/);
    }

    for (const failure of ["lost", "unreachable"]) {
      const result = publish(failure);
      assert.equal(result.status, failure === "lost" ? 0 : 1, result.stderr);
      assert.doesNotMatch(readFileSync(actions, "utf8"), /DELETE/);
      assert.equal(readFileSync(output, "utf8"), verification);
    }

    const complete = publish("none", { draft: false, assets: Object.keys(files) });
    assert.equal(complete.status, 1);
    assert.match(complete.stderr, /already published/);
    assert.equal(readFileSync(output, "utf8"), "");
    assert.equal(readFileSync(actions, "utf8"), "");
  }
});

test("the release attestation must cover the packaged commit and exactly its assets", () => {
  const sha = "a".repeat(40);
  const dmg = { name: "Mira.dmg", digest: { sha256: "b".repeat(64) } };
  const zip = { name: "Mira.zip", digest: { sha256: "c".repeat(64) } };
  const commit = { uri: "pkg:github/owner/mira@v0.6.0", digest: { sha1: sha } };
  const release = {
    tag: "v0.6.0",
    sha,
    assets: {
      "Mira.dmg": `sha256:${dmg.digest.sha256}`,
      "Mira.zip": `sha256:${zip.digest.sha256}`,
    },
  };
  function verify(...subject: (typeof commit | typeof dmg)[]) {
    const result = spawnSync(
      "jq",
      ["-e", "--argjson", "release", JSON.stringify(release), "-f", "scripts/verify-release.jq"],
      {
        cwd: new URL("../", import.meta.url),
        input: JSON.stringify({ verificationResult: { statement: { subject } } }),
        encoding: "utf8",
      },
    );
    assert.ok(result.status === 0 || result.status === 1, result.stderr);
    return result.status === 0;
  }

  assert.ok(verify(commit, zip, dmg));
  assert.ok(!verify({ ...commit, digest: { sha1: "d".repeat(40) } }, zip, dmg));
  assert.ok(!verify(commit, zip, { ...dmg, digest: zip.digest }));
  assert.ok(!verify(commit, dmg));
  assert.ok(!verify(commit, zip, dmg, { ...zip, name: "extra.zip" }));
});
