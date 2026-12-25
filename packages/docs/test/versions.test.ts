import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, mkdtempDisposable, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  cachedSite,
  nightlyBuilds,
  plan,
  pruneCache,
  releaseFile,
  releaseSites,
  releaseTags,
} from "../build-versions.ts";

test("commits since the newest release belong to the nightly that first shipped them", () => {
  const log = [
    "feat: not in a nightly yet (#9)\x1fHEAD -> main, origin/main",
    "fix: second build (#8)\x1ftag: v0.3.2-nightly.20261205.45",
    "perf: also second build (#7)\x1f",
    "feat: first build (#6)\x1forigin/feature, tag: v0.3.2-nightly.20261205.42",
    "perf: also first build\x1f",
  ].join("\n");
  assert.deepEqual(nightlyBuilds(log), [
    {
      version: "0.3.2-nightly.20261205.45",
      subjects: ["fix: second build (#8)", "perf: also second build (#7)"],
    },
    {
      version: "0.3.2-nightly.20261205.42",
      subjects: ["feat: first build (#6)", "perf: also first build"],
    },
  ]);
  assert.deepEqual(nightlyBuilds(""), []);
});

test("a release on an unrelated branch stays out of the version list", async () => {
  await using repo = await mkdtempDisposable(join(tmpdir(), "mira-docs-test-"));
  const git = (...args: string[]) =>
    execFileSync("git", args, { cwd: repo.path, encoding: "utf8" }).trim();
  git("init", "--quiet", "-b", "main");
  git("config", "user.name", "CI");
  git("config", "user.email", "ci@example.org");
  git("config", "core.hooksPath", "/dev/null");
  git("commit", "--quiet", "--no-gpg-sign", "--allow-empty", "-m", "Release");
  git("tag", "--no-sign", "v1.0.0");
  git("switch", "--quiet", "--orphan", "other");
  git("commit", "--quiet", "--no-gpg-sign", "--allow-empty", "-m", "Unrelated");
  git("tag", "--no-sign", "v2.0.0");
  git("switch", "--quiet", "main");

  assert.deepEqual(await releaseTags(repo.path), [
    { tag: "v1.0.0", ref: git("rev-parse", "HEAD") },
  ]);
});

test("the newest release is served at the root and older ones under their tag", () => {
  const targets = plan([
    { tag: "v0.2.0", ref: "v0.2.0" },
    { tag: "v0.10.0", ref: "abc123" },
    { tag: "v0.9.1", ref: "v0.9.1" },
  ]);
  assert.deepEqual(
    targets.map(({ label, base, ref }) => [label, base, ref]),
    [
      ["Nightly", "/nightly/", null],
      ["v0.10.0", "/", "abc123"],
      ["v0.9.1", "/v0.9.1/", "v0.9.1"],
      ["v0.2.0", "/v0.2.0/", "v0.2.0"],
    ],
  );
});

test("moving a tag invalidates just that release, while the menu and changelog affect every release", () => {
  const latest = { label: "v2.0.0", base: "/" };
  const older = { label: "v1.0.0", base: "/v1.0.0/" };
  const versions = [latest, older];
  const targets = [
    { ...latest, ref: "abc" },
    { ...older, ref: "def" },
  ];
  const original = releaseSites(targets, { versions });
  const moved = releaseSites([targets[0], { ...older, ref: "123" }], { versions });
  assert.equal(moved[0].dir, original[0].dir);
  assert.notEqual(moved[1].dir, original[1].dir);

  const menu = releaseSites(targets, {
    versions: [...versions, { label: "v0.9.0", base: "/v0.9.0/" }],
  });
  const nightly = releaseSites(targets, {
    versions,
    unreleased: { since: "2.0.0", builds: [{ version: "2.0.1-nightly.20261210.1", subjects: [] }] },
  });
  for (const [index, site] of original.entries()) {
    assert.notEqual(menu[index].dir, site.dir);
    assert.notEqual(nightly[index].dir, site.dir);
  }
});

test("dev only prepares the requested release and serves its assets at the root", async () => {
  await using temp = await mkdtempDisposable(join(tmpdir(), "mira-docs-test-"));
  const requests: string[] = [];
  const sites = ["/", "/v1.0.0/"].map((base) =>
    cachedSite(base, join(temp.path, base === "/" ? "latest" : base), async (scratch) => {
      requests.push(base);
      const out = join(scratch, "out");
      await mkdir(join(out, "_astro"), { recursive: true });
      await writeFile(join(out, "index.html"), base);
      await writeFile(join(out, "_astro", "site.css"), "");
      return out;
    }),
  );
  for (const path of [
    "/nightly/",
    "/@vite/client",
    "/src/styles/theme.css",
    "/apple-touch-icon.png",
  ]) {
    assert.equal(await releaseFile(sites, path), undefined);
  }
  const old = join(temp.path, "v1.0.0");
  assert.equal(await releaseFile(sites, "/v1.0.0"), join(old, "index.html"));
  assert.equal(await releaseFile(sites, "/_astro/site.css"), join(old, "_astro", "site.css"));
  assert.deepEqual(requests, ["/v1.0.0/"]);
  assert.equal(await releaseFile(sites, "/"), join(temp.path, "latest", "index.html"));
  assert.deepEqual(requests, ["/v1.0.0/", "/"]);
});

test("a failed build can retry, and other builds leave completed releases available", async () => {
  await using temp = await mkdtempDisposable(join(tmpdir(), "mira-docs-test-"));
  const builds: string[] = [];
  const site = (key: string) =>
    cachedSite("/", join(temp.path, key), async (scratch) => {
      builds.push(key);
      const out = join(scratch, "out");
      await mkdir(out);
      await writeFile(join(out, "index.html"), key);
      if (builds.length === 1) throw new Error("interrupted");
      return out;
    });
  const original = site("original");
  await assert.rejects(original.ensure());
  await Promise.all([original.ensure(), original.ensure()]);
  await site("updated").ensure();
  assert.equal(await readFile(join(original.dir, "index.html"), "utf8"), "original");
  await site("original").ensure();
  assert.deepEqual(builds, ["original", "original", "updated"]);
});

test("startup removes stale releases and interrupted builds while preserving active files", async () => {
  await using temp = await mkdtempDisposable(join(tmpdir(), "mira-docs-test-"));
  const old = join(temp.path, "old");
  const current = join(temp.path, "current");
  const unused = join(temp.path, "unused");
  const interrupted = join(temp.path, "build-99999999-interrupted");
  for (const dir of [old, current, unused, interrupted]) await mkdir(dir);
  await pruneCache(temp.path, [{ dir: old }, { dir: current }]);
  assert(!existsSync(unused));
  assert(!existsSync(interrupted));

  const site = cachedSite("/", join(temp.path, "new"), async (scratch) => {
    await pruneCache(temp.path, [{ dir: current }]);
    assert(existsSync(scratch));
    assert(existsSync(old));
    const out = join(scratch, "out");
    await mkdir(out);
    await writeFile(join(out, "index.html"), "new");
    return out;
  });
  await site.ensure();
  assert(existsSync(current));
});
