import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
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
  parseChanges,
  parseVersion,
  plan,
  releaseBody,
  remoteFor,
  withVersion,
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
    releaseBody("- **Updates in the sidebar.** Click to download.\n", changes),
    [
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

test("the body counts the fixes the highlights leave out", () => {
  const fixes = (subjects: readonly string[]) =>
    subjects.map((subject, index) => ({ sha: `${index}`.padStart(8, "0"), subject, body: "" }));
  const note = "- **Sidebar updates.** Click to download.\n";
  const changes = fixes([
    "fix: one",
    "fix(ui): two",
    "perf: three",
    "fix!: four",
    "feat: five",
    "docs: six",
  ]);
  assert.match(
    releaseBody(note, changes),
    /^- \*\*Sidebar.*\n\nPlus 3 more fixes and improvements\.\n\n<details>/,
  );
  assert.match(releaseBody(note, changes.slice(0, 2)), /\n\nPlus 1 more fix or improvement\.\n\n/);
  assert.doesNotMatch(releaseBody(note, changes.slice(4)), /Plus/);
});

test("notes are a few short highlights and leave the changelog to the script", () => {
  const note = "- **Sidebar updates.** Click to download.";
  assert.throws(() => checkNotes(""));
  assert.throws(() => checkNotes("Updates in the sidebar."));
  assert.throws(() => checkNotes("- Fixes a crash."));
  assert.throws(() => checkNotes(`${note}\n<details>`));
  assert.throws(() => checkNotes(Array(6).fill(note).join("\n")));
  const lead = "- **Sidebar updates.** ";
  assert.throws(() => checkNotes(lead + "a".repeat(120 - lead.length)));
  assert.equal(checkNotes(lead + "a".repeat(119 - lead.length)).length, 119);
  assert.equal(checkNotes(`${note}\n\n${note}\n`), `${note}\n${note}`);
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
