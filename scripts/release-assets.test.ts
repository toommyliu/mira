import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";

const commit = "a".repeat(40);
const bump = "b".repeat(40);
const runner = "Mira.Skua-osx-arm64.zip";
const names = [runner, "Mira.dmg", "Mira.zip"];
const stable = "0.6.0";
const nightly = "0.5.1-nightly.20261211.42";

function fixture(t: TestContext, version: string) {
  const dir = mkdtempSync(join(tmpdir(), "mira-release-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = (name: string) => join(dir, name);
  const script = (name: string, body: string) =>
    writeFileSync(file(name), `#!/bin/sh\nset -eu\n${body}\n`, { mode: 0o755 });
  const read = (name: string) => readFileSync(file(name), "utf8");
  const write = (name: string, data: string) => writeFileSync(file(name), data);
  const prerelease = version !== stable;
  const sha = prerelease ? commit : bump;
  const title = prerelease ? "Mira Nightly #42 · Dec 11, 2026" : "Mira 0.6.0";
  const repo = "repos/owner/mira";
  const out = `target/releases/${version}`;
  for (const path of [
    "scripts",
    "packages/docs/src/content/docs",
    "Mira.app/Contents/Resources/skua",
    "notices",
    "skua",
    out,
  ]) {
    mkdirSync(file(path), { recursive: true });
  }
  for (const name of ["release.ts", "nightly.ts", "package_skua.py"]) {
    copyFileSync(new URL(name, import.meta.url), file(`scripts/${name}`));
  }
  write("packages/docs/src/content/docs/changelog.md", "# Changelog\n");
  write("notes", "### New\n- Scripts can follow tabs.\n");
  write("skua/runner-notice.txt", "Test notices");
  write("writes", "");
  write("head", commit);
  script(
    "git",
    `
case "$*" in
  "remote -v") echo "origin https://github.com/owner/mira.git (push)" ;;
  "fetch "*|"status "*) ;;
  "rev-parse "*|"merge-base "*) cat head ;;
  "show "*) cat Cargo.toml ;;
  "log -1 "*) if [ "$(cat head)" = "${bump}" ]; then echo 'chore: release 0.6.0'; else echo 'feat: tabs'; fi ;;
  "log "*) printf '\\036${commit}\\037feat: tabs\\037' ;;
  "commit "*) echo '${bump}' > head ;;
  "push "*) echo push >> writes ;;
  "ls-remote origin refs/heads/main") cat head ;;
  "ls-remote origin refs/tags/"*)
    if test -f tag; then
      if test "$FAIL" = annotated; then
        printf '%s\\t%s\\n' 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee' "$3" "$(cat tag)" "$4"
      else
        printf '%s\\t%s\\n' "$(cat tag)" "$3"
      fi
    fi ;;
  *) echo "Unexpected git $*" >&2; exit 1 ;;
esac`,
  );
  script("pnpm", ":");
  script("cargo", ":");
  script(
    "scripts/package-app",
    `
touch packaged
grep -Fx 'version = "${version}"' Cargo.toml
test "$(cat head)" = "${sha}"`,
  );
  script(
    "scripts/smoke-skua",
    `
unzip -p "$1" identity.json
case "$FAIL" in
  late-writer) (sleep 0.3; echo late >> "$1") & ;;
  smoke-write) echo changed >> "$1" ;;
  smoke-zip) echo changed >> "$(dirname "$1")/Mira.zip" ;;
  smoke-dmg) echo changed >> "$(dirname "$1")/Mira.dmg" ;;
esac`,
  );
  script(
    "hdiutil",
    `
case "$1" in
  attach) unzip -q "$6" -d "$5" ;;
  detach) rm -r "$2/Mira.app" ;;
  *) exit 1 ;;
esac`,
  );
  if (process.platform !== "darwin") {
    script(
      "plutil",
      `python3 -c 'import sys,plistlib; print(plistlib.loads(sys.stdin.buffer.read())["MiraReleaseVersion"])'`,
    );
  }
  script(
    "gh",
    `
case "$*" in
  "api ${repo} --jq .default_branch") echo main ;;
  "api ${repo}/releases/latest "*) echo 'HTTP 404' >&2; exit 1 ;;
  "api ${repo}/actions/runs/42 "*) echo 2026-12-11T12:00:00Z ;;
  "run list "*) echo '[{"databaseId":17,"conclusion":"success","status":"completed"}]' ;;
  "api ${repo}/releases?per_page=100&page=1 "*)
    if test "$FAIL" = duplicate; then
      jq '[.] + [range(99) | null]' release
    elif test -f release; then jq -s "$4" release; else echo '[]'; fi ;;
  "api ${repo}/releases?"*) if test -f release; then jq -s "$4" release; else echo '[]'; fi ;;
  "api ${repo}/releases --method POST --input -")
    test ! -f release
    jq -e 'select(.draft == true) + {id: 7, assets: []}' > release
    echo create >> writes
    cat release ;;
  "api ${repo}/releases/assets/"*" --method DELETE")
    jq -e '.draft' release >/dev/null
    id=$(basename "$2")
    jq --argjson id "$id" 'del(.assets[] | select(.id == $id))' release > next
    mv next release
    echo "delete $id" >> writes ;;
  "release upload v${version} --repo owner/mira "*)
    jq -e '.draft' release >/dev/null
    shift 5
    for path do
      name=$(basename "$path")
      test "$path" = "$PWD/${out}/$name"
      jq -e --arg name "$name" 'all(.assets[]; .name != $name)' release >/dev/null
      digest=$(shasum -a 256 "$path" | cut -d' ' -f1)
      size=$(wc -c < "$path")
      jq --arg name "$name" --arg digest "sha256:$digest" --argjson size "$size" \
        '.assets += [{id: (([.assets[].id] | max // 0) + 1), name: $name, digest: $digest, size: $size, state: "uploaded"}]' release > next
      mv next release
      echo "upload $name" >> writes
      if test "$FAIL" = "$name"; then exit 1; fi
    done
    if test "$FAIL" = tag; then echo "${"f".repeat(40)}" > tag; fi ;;
  "api ${repo}/releases/7")
    case "$FAIL" in
      hash) jq '.assets[].digest = null' release ;;
      published) jq '.draft = false' release ;;
      after) jq 'if (.assets | length) == 3 then .draft = false else . end' release ;;
      *) cat release ;;
    esac ;;
  "api ${repo}/releases/7 --method PATCH -F draft=false -f make_latest=${!prerelease}${prerelease ? ` -f name=${title}` : ""}")
    jq -e 'select(.draft == true) | .draft = false' release > next
    mv next release
    echo "${sha}" > tag
    echo publish >> writes
    if test "$FAIL" = stale; then jq '.assets[2].digest = null' release; else cat release; fi ;;
  *) echo "Unexpected gh $*" >&2; exit 1 ;;
esac`,
  );

  const zip = (name: string, ...paths: string[]) => {
    rmSync(file(`${out}/${name}`), { force: true });
    execFileSync("zip", ["-qr", file(`${out}/${name}`), ...paths], { cwd: dir });
  };
  const identity = {
    name: "Mira.Skua",
    build: `${version}+${sha}`,
    runtime: "10.0.16",
    protocol: 1,
    rid: "osx-arm64",
  };
  const digest = (name: string) =>
    createHash("sha256")
      .update(readFileSync(file(`${out}/${name}`)))
      .digest("hex");
  function pack(fault = "") {
    write(
      "notices/README.txt",
      fault === "private" ? "Private test build. Do not distribute." : "Test notices",
    );
    write(
      "identity.json",
      JSON.stringify({ ...identity, ...(fault === "identity" && { protocol: 2 }) }),
    );
    zip(runner, "notices", "identity.json");
    const manifest = {
      ...identity,
      sdk: "10.0.304",
      asset: runner,
      bytes: readFileSync(file(`${out}/${runner}`)).length,
      sha256: digest(runner),
      ...(fault === "commit" && { build: `${version}+${commit}` }),
      ...(fault === "hash" && { sha256: "0".repeat(64) }),
      ...(fault === "size" && { bytes: 1 }),
    };
    const embedded = "Mira.app/Contents/Resources/skua/manifest.json";
    write(embedded, JSON.stringify(manifest));
    write(
      "Mira.app/Contents/Info.plist",
      `<?xml version="1.0"?><plist version="1.0"><dict><key>MiraReleaseVersion</key><string>${fault === "version" ? "0.5.0" : version}</string></dict></plist>`,
    );
    zip("Mira.zip", "Mira.app");
    if (fault === "dmg") write(embedded, "{}");
    zip("Mira.dmg", "Mira.app");
  }
  function run(fail = "", mode = prerelease ? "publish" : "ci") {
    const current = read("head").trim() === bump ? stable : "0.5.0";
    write(
      "Cargo.toml",
      `[package]\nname = "mira"\nversion = "${current}"\nrepository = "https://github.com/owner/mira"\n`,
    );
    const command = prerelease
      ? ["scripts/nightly.ts", mode]
      : ["scripts/release.ts", mode, version, "--notes", "notes"];
    if (!prerelease && mode === "publish") command.push("--dry-run");
    return spawnSync(process.execPath, command, {
      cwd: dir,
      encoding: "utf8",
      env: {
        PATH: `${dir}:/usr/bin:/bin`,
        GITHUB_ACTIONS: "true",
        GITHUB_REPOSITORY: "owner/mira",
        GITHUB_REF_NAME: "main",
        GITHUB_OUTPUT: file("output"),
        GITHUB_STEP_SUMMARY: file("summary"),
        NIGHTLY_SHA: commit,
        GITHUB_EVENT_NAME: "schedule",
        GITHUB_RUN_ID: "42",
        GITHUB_RUN_NUMBER: "42",
        FAIL: fail,
      },
    });
  }
  function query(filter: string) {
    return execFileSync("jq", ["-r", filter, file("release")], { encoding: "utf8" }).trim();
  }
  function checkPublished() {
    const release: unknown = JSON.parse(
      query(
        "{name,draft,tag_name,target_commitish,prerelease,assets:[.assets[]|{name,digest}]|sort_by(.name)}",
      ),
    );
    assert.deepEqual(release, {
      name: title,
      draft: false,
      tag_name: `v${version}`,
      target_commitish: sha,
      prerelease,
      assets: names.map((name) => ({ name, digest: `sha256:${digest(name)}` })),
    });
  }
  function edit(filter: string) {
    write("release", query(filter));
  }
  return { run, read, write, pack, checkPublished, edit };
}

for (const version of [stable, nightly]) {
  test(`${version} publishes one verified set and reuses an interrupted upload`, (t) => {
    const f = fixture(t, version);
    f.pack();
    const first = f.run(runner);
    assert.notEqual(first.status, 0);
    assert.match(f.read("writes"), /create\nupload Mira.Skua-osx-arm64.zip\n$/);
    const retry = f.run();
    assert.equal(retry.status, 0, retry.stderr);
    f.checkPublished();
    assert.equal(f.read("writes").split(`upload ${runner}`).length, 2);
  });
}

test("a same-commit nightly retry validates published assets without changing them", (t) => {
  const f = fixture(t, nightly);
  f.pack();
  const first = f.run();
  assert.equal(first.status, 0, first.stderr);
  const writes = f.read("writes");
  f.edit('.published_at = "2024-01-01T00:00:00Z"');
  const retry = f.run();
  assert.equal(retry.status, 0, retry.stderr);
  assert.match(f.read("summary"), /Already published/);
  const published = f.read("release");
  for (const date of ["2024-01-01T00:00:00Z", new Date().toISOString()]) {
    for (const damage of [".assets[0].digest = null", ".assets[0].size = 0"]) {
      f.write("release", published);
      f.edit(`.published_at = "${date}" | ${damage}`);
      for (const mode of ["check", "publish"]) {
        const result = f.run("", mode);
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /published but incomplete/);
      }
    }
  }
  assert.equal(f.read("writes"), writes);
});

test("the nightly cooldown cannot hide a published tag with a different release target", (t) => {
  const f = fixture(t, nightly);
  f.pack();
  const first = f.run();
  assert.equal(first.status, 0, first.stderr);
  const writes = f.read("writes");
  f.edit(
    `.target_commitish = "main" | .published_at = "${new Date().toISOString()}" | .assets[0].size = 0`,
  );
  for (const tag of ["lightweight", "annotated"]) {
    for (const mode of ["check", "publish"]) {
      const result = f.run(tag, mode);
      assert.notEqual(result.status, 0, tag);
      assert.match(result.stderr, /does not match/);
    }
  }
  assert.equal(f.read("writes"), writes);
});

test("direct nightly publication refuses a private runner before changing the build", (t) => {
  const f = fixture(t, nightly);
  f.write("skua/runner-notice.txt", "Private test build. Do not distribute.");
  const result = f.run();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /not been cleared for distribution/);
  assert.match(f.read("Cargo.toml"), /version = "0.5.0"/);
  assert.throws(() => f.read("packaged"), { code: "ENOENT" });
  assert.equal(f.read("writes"), "");
});

test("private runner notices block stable planning and CI before packaging", (t) => {
  const f = fixture(t, stable);
  f.write("skua/runner-notice.txt", "Private test build. Do not distribute.");
  for (const mode of ["publish", "ci"]) {
    const result = f.run("", mode);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /not been cleared for distribution/);
  }
  assert.throws(() => f.read("packaged"), { code: "ENOENT" });
  assert.equal(f.read("writes"), "");
});

test("a new build replaces stale draft bytes and leaves a published release alone", (t) => {
  const f = fixture(t, stable);
  f.pack();
  assert.notEqual(f.run("hash").status, 0);
  assert.doesNotMatch(f.read("writes"), /publish/);
  f.edit('.assets[0].digest = "sha256:old" | .assets[1].state = "starter"');
  const retry = f.run();
  assert.equal(retry.status, 0, retry.stderr);
  f.checkPublished();
  const writes = f.read("writes");
  assert.equal(f.run().status, 0);
  const published = f.read("release");
  for (const broken of [
    ".assets[0].digest = null",
    '.assets[1].digest = "sha256:old"',
    '.assets[2].digest = "sha256:" + ("z" * 64)',
    ".assets[0].size = 0",
    ".assets[1].size = -1",
    ".assets[2].size = null",
    "del(.assets[0])",
  ]) {
    f.write("release", published);
    f.edit(broken);
    assert.notEqual(f.run().status, 0, broken);
    assert.equal(f.read("writes"), writes);
  }
});

test("a stale publication response fails without modifying the published release", (t) => {
  const f = fixture(t, stable);
  f.pack();
  assert.notEqual(f.run("stale").status, 0);
  const writes = f.read("writes");
  assert.match(writes, /publish/);
  assert.equal(f.run().status, 0);
  assert.equal(f.read("writes"), writes);
});

test("local identity, integrity and provenance failures stop before any remote writes", (t) => {
  const f = fixture(t, stable);
  for (const fault of ["private", "dmg", "hash", "size", "commit", "identity", "version"]) {
    f.pack(fault);
    const result = f.run();
    assert.notEqual(result.status, 0, fault);
    assert.equal(f.read("writes"), "", fault);
  }
});

test("the final smoke check cannot leave a writer or publish changed bytes", (t) => {
  const f = fixture(t, stable);
  for (const fault of ["smoke-write", "smoke-zip", "smoke-dmg"]) {
    f.pack();
    const changed = f.run(fault);
    assert.notEqual(changed.status, 0, fault);
    assert.equal(f.read("writes"), "", fault);
  }
  f.pack();
  const clean = f.run("late-writer");
  assert.equal(clean.status, 0, clean.stderr);
  f.checkPublished();
});

test("publication stops when another writer publishes the draft or changes the tag", (t) => {
  const f = fixture(t, stable);
  f.pack();
  assert.notEqual(f.run("published").status, 0);
  assert.doesNotMatch(f.read("writes"), /upload/);
  for (const fault of ["after", "tag"]) {
    if (fault === "tag") f.edit("del(.assets[0])");
    assert.notEqual(f.run(fault).status, 0);
    assert.doesNotMatch(f.read("writes"), /publish/);
  }
  const writes = f.read("writes");
  assert.notEqual(f.run().status, 0);
  assert.equal(f.read("writes"), writes);
});

test("a retry refuses ambiguous drafts and changes to the target or channel", (t) => {
  const f = fixture(t, stable);
  f.pack();
  assert.notEqual(f.run(runner).status, 0);
  const writes = f.read("writes");
  assert.notEqual(f.run("duplicate").status, 0);
  f.edit(`.target_commitish = "${commit}"`);
  assert.notEqual(f.run().status, 0);
  f.edit(`.target_commitish = "${bump}" | .prerelease = true`);
  assert.notEqual(f.run().status, 0);
  assert.equal(f.read("writes"), writes);
});
