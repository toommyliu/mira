import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { mkdtemp, readFile, rmdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export type Version = { readonly major: number; readonly minor: number; readonly patch: number };

export type Change = { readonly sha: string; readonly subject: string; readonly body: string };

export type Repository = { readonly owner: string; readonly name: string };

const root = fileURLToPath(new URL("../", import.meta.url));
const manifestPath = join(root, "Cargo.toml");
const changelogPath = join(root, "packages/docs/src/content/docs/changelog.md");
const usage = `Usage:
  pnpm release changes
  pnpm release publish <version> --notes <file> [--dry-run]
  pnpm release ci <version> --notes <file>`;

export const nightlyTag = /^v\d+\.\d+\.\d+-nightly\.(\d{4})(\d{2})(\d{2})\.([1-9]\d*)$/;

export function nightlyBuild(version: string) {
  const [, year, month, day, run] = nightlyTag.exec(`v${version}`) ?? [];
  if (!run) throw new Error(`Invalid nightly version: ${version}`);
  const date = new Date(`${year}-${month}-${day}T00:00:00Z`).toLocaleDateString("en-US", {
    dateStyle: "medium",
    timeZone: "UTC",
  });
  return { date, run };
}

export function parseVersion(text: string): Version {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(text.trim());
  if (!match) throw new Error(`${text} isn't a version like 1.2.3`);
  const [major, minor, patch] = match.slice(1).map(Number) as [number, number, number];
  return { major, minor, patch };
}

export function formatVersion(version: Version): string {
  return `${version.major}.${version.minor}.${version.patch}`;
}

export function isNewer(next: Version, current: Version): boolean {
  return (
    (next.major - current.major || next.minor - current.minor || next.patch - current.patch) > 0
  );
}

function packageSection(manifest: string): { readonly start: number; readonly end: number } {
  const start = manifest.indexOf("[package]");
  if (start === -1) throw new Error("Cargo.toml has no [package] section");
  const next = manifest.indexOf("\n[", start + 1);
  return { start, end: next === -1 ? manifest.length : next };
}

function packageField(manifest: string, field: string): string {
  const { start, end } = packageSection(manifest);
  const match = new RegExp(`^${field} = "([^"]+)"$`, "m").exec(manifest.slice(start, end));
  if (!match?.[1]) throw new Error(`Cargo.toml's [package] has no ${field}`);
  return match[1];
}

export function manifestVersion(manifest: string): Version {
  return parseVersion(packageField(manifest, "version"));
}

export function manifestRepository(manifest: string): Repository {
  const url = packageField(manifest, "repository");
  const match = /^https:\/\/github\.com\/([^/]+)\/([^/]+?)(?:\.git)?\/?$/.exec(url);
  if (!match?.[1] || !match[2]) throw new Error(`${url} isn't a GitHub repository`);
  return { owner: match[1], name: match[2] };
}

export function withVersion(manifest: string, version: string): string {
  const { start, end } = packageSection(manifest);
  const section = manifest.slice(start, end);
  const bumped = section.replace(/^version = "[^"]+"$/m, `version = "${version}"`);
  return manifest.slice(0, start) + bumped + manifest.slice(end);
}

export function remoteFor(remotes: string, repository: Repository): string {
  const wanted = `github.com/${repository.owner}/${repository.name}`.toLowerCase();
  for (const line of remotes.split("\n")) {
    const [name, url] = line.split(/\s+/);
    if (!name || !url) continue;
    const normalized = url
      .toLowerCase()
      .replace(/^git@github\.com:/, "github.com/")
      .replace(/^https:\/\//, "")
      .replace(/\.git$/, "");
    if (normalized === wanted) return name;
  }
  throw new Error(`No git remote points at ${wanted}`);
}

const sections = ["New", "Bugfixes and improvements"];
const longest = 120;
const wording: readonly (readonly [RegExp, string])[] = [
  [/\bMira\b/, "Leave out the app's name"],
  [/\byou(r|rs)?\b/i, 'Say what changed without "you"'],
];
const guide = `
Write the notes to a file, then check them:
  pnpm release publish <version> --notes <file> --dry-run

### New
- **Name of a feature that needs setup.** The shortest path to it, using the labels in the app.
- Scripts can <what a script-only feature lets them do>.

### Bugfixes and improvements
- One sentence on what a player or script author notices, most noticed first.

Merge commits that make one change into one note. Say what changed for the player, never how:
Ruffle updates and perf work become a line like "Ruffle is updated for better performance."
Leave out a section with nothing in it.`;
const afterPublish = `
The Release workflow has started on the default branch. Follow it with gh run watch.
If it fails, fix the cause and rerun the same publish. It resumes from the release commit while
that commit is the branch tip. If something merged after it, release the next patch version.`;

export function checkNotes(notes: string): string {
  const lines = notes
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "");
  if (lines.length === 0) throw new Error("The notes file is empty");
  const order = sections.map((section) => `"### ${section}"`).join(" then ");
  const out: string[] = [];
  let section = -1;
  let items = 0;
  for (const line of lines) {
    const heading = /^### (.+)$/.exec(line);
    if (heading) {
      const next = sections.indexOf(heading[1] ?? "");
      if (next <= section) throw new Error(`Sections are ${order}, each at most once: ${line}`);
      if (section >= 0 && items === 0) throw new Error(`### ${sections[section]} is empty`);
      if (out.length > 0) out.push("");
      out.push(line);
      section = next;
      items = 0;
      continue;
    }
    if (section < 0) throw new Error(`Start with a section heading, ${order}: ${line}`);
    const bullet = line.startsWith("- **") ? /^- \*\*[^*]+\.\*\* \S.*\.$/ : /^- \S.*\.$/;
    if (!bullet.test(line)) {
      throw new Error(`Each note is "- One sentence." or "- **Lead.** One sentence.": ${line}`);
    }
    if (line.length >= longest)
      throw new Error(`Keep each note under ${longest} characters: ${line}`);
    for (const [pattern, problem] of wording) {
      if (pattern.test(line)) throw new Error(`${problem}: ${line}`);
    }
    out.push(line);
    items++;
  }
  if (items === 0) throw new Error(`### ${sections[section]} is empty`);
  return out.join("\n");
}

export function releaseBody(notes: string, changes: readonly Change[]): string {
  return [checkNotes(notes), "", changelog(changes)].join("\n");
}

export function changelog(changes: readonly Change[]): string {
  const log = changes.map((change) => `- ${change.subject} (${change.sha.slice(0, 8)})`);
  const count = `${changes.length} ${changes.length === 1 ? "change" : "changes"}`;
  return [
    "<details>",
    `<summary>Full changelog (${count})</summary>`,
    "",
    ...(log.length > 0 ? log : ["- No commits since the last release."]),
    "",
    "</details>",
    "",
  ].join("\n");
}

export function withRelease(
  changelog: string,
  release: {
    readonly slug: string;
    readonly version: string;
    readonly date: Date;
    readonly notes: string;
  },
): string {
  const day = release.date.toLocaleDateString("en-US", { dateStyle: "long", timeZone: "UTC" });
  const link = `https://github.com/${release.slug}/releases/tag/v${release.version}`;
  const entry = [
    `## ${release.version}`,
    "",
    `${day} · [GitHub release](${link})`,
    "",
    release.notes.trim().replace(/^### .+$/gm, "$&\n"),
    "",
  ].join("\n");
  const at = changelog.search(/^## /m);
  if (at === -1) return `${changelog.trimEnd()}\n\n${entry}`;
  return `${changelog.slice(0, at)}${entry}\n${changelog.slice(at)}`;
}

export type Plan = "bump" | "resume";

export const releaseCommit = /^chore: release \d+\.\d+\.\d+$/;

export function releaseSubject(version: Version): string {
  return `chore: release ${formatVersion(version)}`;
}

export function plan(
  version: Version,
  current: Version,
  head: string,
  latest: string | null,
): Plan {
  const name = formatVersion(version);
  const resumable = name === formatVersion(current) && head === releaseSubject(version);
  if (latest === `v${name}`) {
    if (resumable) return "resume";
    throw new Error(`${name} is already published`);
  }
  if (latest !== null && !isNewer(version, parseVersion(latest.slice(1)))) {
    throw new Error(`${name} isn't newer than the published ${latest}`);
  }
  if (isNewer(version, current)) return "bump";
  if (resumable) return "resume";
  throw new Error(`${name} isn't newer than ${formatVersion(current)}`);
}

export function parseChanges(log: string): Change[] {
  return log
    .split("\x1e")
    .map((record) => record.trim())
    .filter((record) => record !== "")
    .map((record) => {
      const [sha = "", subject = "", body = ""] = record.split("\x1f");
      return { sha, subject, body: body.trim() };
    })
    .filter((change) => !releaseCommit.test(change.subject));
}

export function run(command: string, args: readonly string[], inherit = false): string {
  return execFileSync(command, args, {
    cwd: root,
    encoding: "utf8",
    stdio: inherit ? "inherit" : ["ignore", "pipe", "inherit"],
  });
}

function latestTag(repository: Repository): string | null {
  try {
    const tag = execFileSync(
      "gh",
      ["api", `repos/${repository.owner}/${repository.name}/releases/latest`, "--jq", ".tag_name"],
      { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    ).trim();
    return tag || null;
  } catch (error) {
    const stderr = String((error as { stderr?: unknown }).stderr ?? "");
    if (stderr.includes("HTTP 404")) return null;
    throw new Error(`Couldn't read the latest release: ${stderr.trim() || String(error)}`);
  }
}

const runnerName = "Mira.Skua-osx-arm64.zip";
const dmgName = "Mira.dmg";
const zipName = "Mira.zip";
const assetNames = [dmgName, zipName, runnerName];

type Release = {
  slug: string;
  version: string;
  sha: string;
  remote: string;
  nightly: boolean;
};

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function tagCommit(remote: string, tag: string) {
  const ref = `refs/tags/${tag}`;
  const peeled = `${ref}^{}`;
  const lines = run("git", ["ls-remote", remote, ref, peeled]).trim().split("\n");
  const target = lines.find((line) => line.endsWith(`\t${peeled}`)) ?? lines[0];
  return target?.split("\t")[0];
}

function checkTag(remote: string, tag: string, sha: string | null) {
  const ref = tagCommit(remote, tag);
  if (ref && ref !== sha) throw new Error(`${tag} points to another commit`);
  return Boolean(ref);
}

function parseRelease(value: unknown, release: Release) {
  const tag = `v${release.version}`;
  if (
    !isObject(value) ||
    typeof value.id !== "number" ||
    value.tag_name !== tag ||
    value.target_commitish !== release.sha ||
    value.prerelease !== release.nightly ||
    typeof value.draft !== "boolean" ||
    !Array.isArray(value.assets)
  ) {
    throw new Error(`${tag} does not match this release`);
  }
  const assets = value.assets.map((asset: unknown) => {
    if (
      !isObject(asset) ||
      typeof asset.id !== "number" ||
      typeof asset.name !== "string" ||
      !assetNames.includes(asset.name)
    ) {
      throw new Error(`Unexpected asset on ${tag}`);
    }
    return {
      id: asset.id,
      name: asset.name,
      state: asset.state,
      digest: asset.digest,
      size: asset.size,
    };
  });
  if (new Set(assets.map((asset) => asset.name)).size !== assets.length) {
    throw new Error(`Duplicate assets on ${tag}`);
  }
  if (
    !value.draft &&
    (assets.length !== assetNames.length ||
      assets.some(
        ({ state, digest, size }) =>
          state !== "uploaded" ||
          typeof size !== "number" ||
          !Number.isSafeInteger(size) ||
          size <= 0 ||
          typeof digest !== "string" ||
          !/^sha256:[0-9a-f]{64}$/.test(digest),
      ))
  ) {
    throw new Error(`${tag} is already published but incomplete`);
  }
  return { id: value.id, draft: value.draft, assets };
}

export function findRelease(release: Release, step: Plan = "resume") {
  const tag = `v${release.version}`;
  const tagged = checkTag(release.remote, tag, step === "bump" ? null : release.sha);
  const matches: unknown[] = [];
  // GitHub's get-by-tag endpoint omits drafts.
  for (let page = 1; ; page++) {
    const results: unknown = JSON.parse(
      run("gh", [
        "api",
        `repos/${release.slug}/releases?per_page=100&page=${page}`,
        "--jq",
        `map(if .tag_name == "${tag}" then . else null end)`,
      ]),
    );
    if (!Array.isArray(results)) throw new Error("Invalid GitHub release list");
    matches.push(...results.filter((entry) => entry !== null));
    if (results.length < 100) break;
  }
  if (!matches.length) return null;
  if (step === "bump" || matches.length !== 1) throw new Error(`${tag} already exists`);
  const existing = parseRelease(matches[0], release);
  if (!existing.draft && !tagged) throw new Error(`${tag} is published without a tag`);
  return existing;
}

function fetchCommit(remote: string, ref: string): string {
  run("git", ["fetch", "--quiet", "--no-tags", remote, ref]);
  return run("git", ["rev-parse", "FETCH_HEAD"]).trim();
}

function changesSince(remote: string, tip: string, tag: string | null): Change[] {
  const range = [tip];
  if (tag) range.unshift(`^${fetchCommit(remote, `refs/tags/${tag}`)}`);
  return parseChanges(run("git", ["log", "--no-merges", "--format=%H%x1f%s%x1f%b%x1e", ...range]));
}

async function context() {
  const repository = manifestRepository(await readFile(manifestPath, "utf8"));
  const slug = `${repository.owner}/${repository.name}`;
  const remote = remoteFor(run("git", ["remote", "-v"]), repository);
  const branch = run("gh", ["api", `repos/${slug}`, "--jq", ".default_branch"]).trim();
  const tip = fetchCommit(remote, `refs/heads/${branch}`);
  const tag = latestTag(repository);
  return {
    manifest: run("git", ["show", `${tip}:Cargo.toml`]),
    head: run("git", ["log", "-1", "--format=%s", tip]).trim(),
    slug,
    remote,
    branch,
    tip,
    tag,
    changes: changesSince(remote, tip, tag),
  };
}

async function changes(): Promise<void> {
  const { manifest, remote, branch, tag, changes } = await context();
  const version = formatVersion(manifestVersion(manifest));
  console.log(`Mira ${version} on ${remote}/${branch}, last release ${tag ?? "none"}`);
  for (const change of changes) {
    console.log(`\n${change.sha.slice(0, 8)} ${change.subject}`);
    if (change.body) console.log(change.body.replace(/^/gm, "  "));
  }
  console.log(guide);
}

async function prepare(versionText: string, notesPath: string) {
  const current = await context();
  const { manifest, slug, remote, branch, tip, head, tag } = current;
  const version = parseVersion(versionText);
  const name = `v${formatVersion(version)}`;
  const step = plan(version, manifestVersion(manifest), head, tag);
  const existing = findRelease(
    { slug, version: formatVersion(version), sha: tip, remote, nightly: false },
    step,
  );
  if (!existing || existing.draft) {
    checkRunnerNotice(await readFile(join(root, "skua/runner-notice.txt"), "utf8"));
  }
  const notes = checkNotes(await readFile(notesPath, "utf8"));
  const body = releaseBody(notes, current.changes);
  const action =
    existing && !existing.draft ? "Already published" : step === "resume" ? "Resume" : "Release";
  const at = `${remote}/${branch} at ${tip.slice(0, 8)}`;
  console.log(`${action} ${name} to ${slug} (${at}), previous ${tag ?? "none"}\n`);
  if (!existing) console.log(body);
  return { ...current, version, name, step, existing, notes, body };
}

async function publish(versionText: string, notesPath: string, dryRun: boolean): Promise<void> {
  const { slug, branch, version, notes, existing } = await prepare(versionText, notesPath);
  if (existing && !existing.draft) return;
  if (dryRun) {
    console.log("\nThe notes pass. Run the same command without --dry-run to start the release.");
    return;
  }
  run(
    "gh",
    [
      "workflow",
      "run",
      "release.yml",
      "--repo",
      slug,
      "--ref",
      branch,
      "-f",
      `version=${formatVersion(version)}`,
      "-f",
      `notes=${notes}`,
    ],
    true,
  );
  console.log(afterPublish);
}

async function ci(versionText: string, notesPath: string): Promise<void> {
  if (process.env["GITHUB_ACTIONS"] !== "true") {
    throw new Error("Releases run in the Release workflow. Start one with pnpm release publish");
  }
  const { manifest, slug, remote, branch, tip, version, step, existing, notes, body } =
    await prepare(versionText, notesPath);
  if (existing && !existing.draft) return;
  if (run("git", ["rev-parse", "HEAD"]).trim() !== tip) {
    throw new Error(`HEAD isn't the tip of ${remote}/${branch}`);
  }
  if (run("git", ["status", "--porcelain", "--untracked-files=no"]).trim()) {
    throw new Error("The checkout has uncommitted changes");
  }
  if (step === "bump") {
    await writeFile(manifestPath, withVersion(manifest, formatVersion(version)));
    const release = { slug, version: formatVersion(version), date: new Date(), notes };
    await writeFile(changelogPath, withRelease(await readFile(changelogPath, "utf8"), release));
    run("pnpm", ["exec", "oxfmt", changelogPath]);
    run("cargo", ["update", "--workspace", "--offline", "--quiet"]);
    run("git", [
      "commit",
      "--quiet",
      "-m",
      releaseSubject(version),
      "--",
      "Cargo.toml",
      "Cargo.lock",
      changelogPath,
    ]);
  }
  const sha = run("git", ["rev-parse", "HEAD"]).trim();
  await publishAssets({
    slug,
    sha,
    version: formatVersion(version),
    remote,
    nightly: false,
    step,
    branch,
    body,
  });
}

export function nightlyTitle(version: string): string {
  const { date, run } = nightlyBuild(version);
  return `Mira Nightly #${run} · ${date}`;
}

async function fingerprint(file: string) {
  const hash = createHash("sha256");
  const stream = createReadStream(file);
  for await (const chunk of stream) hash.update(chunk);
  return { file, size: stream.bytesRead, sha256: hash.digest("hex") };
}

function checkAppVersion(plist: string, version: string) {
  const actual = execFileSync("plutil", ["-extract", "MiraReleaseVersion", "raw", "-o", "-", "-"], {
    input: plist,
    encoding: "utf8",
  }).trim();
  if (actual !== version) throw new Error(`Expected Mira ${version}, got ${actual}`);
}

export function privateRunner(notices: string) {
  return !notices.trim() || /private test build|do not distribute/i.test(notices);
}

export function checkRunnerNotice(notices: string) {
  if (privateRunner(notices)) {
    throw new Error("The Skua runner has not been cleared for distribution");
  }
}

async function verifyAssets({ version, sha }: Release) {
  const out = join(root, "target", "releases", version);
  const runner = join(out, runnerName);
  const zip = join(out, zipName);
  const dmg = join(out, dmgName);
  const archive = await fingerprint(runner);
  const files = new Map([
    [runnerName, archive],
    [zipName, await fingerprint(zip)],
    [dmgName, await fingerprint(dmg)],
  ]);
  const notices = run("unzip", ["-p", runner, "notices/README.txt"]);
  checkRunnerNotice(notices);
  const contents = "Mira.app/Contents";
  const manifest = `${contents}/Resources/skua/manifest.json`;
  const info = `${contents}/Info.plist`;
  const embedded = run("unzip", ["-p", zip, manifest]);
  checkAppVersion(run("unzip", ["-p", zip, info]), version);
  const mount = await mkdtemp(join(tmpdir(), "mira-dmg-"));
  try {
    run("hdiutil", ["attach", "-readonly", "-nobrowse", "-mountpoint", mount, dmg]);
    try {
      checkAppVersion(await readFile(join(mount, info), "utf8"), version);
      if ((await readFile(join(mount, manifest), "utf8")) !== embedded) {
        throw new Error("Mira.dmg and Mira.zip contain different Skua manifests");
      }
    } finally {
      run("hdiutil", ["detach", mount]);
    }
  } finally {
    await rmdir(mount);
  }
  const metadata: unknown = JSON.parse(embedded);
  if (
    !isObject(metadata) ||
    metadata.asset !== runnerName ||
    metadata.bytes !== archive.size ||
    metadata.sha256 !== archive.sha256 ||
    metadata.name !== "Mira.Skua" ||
    metadata.build !== `${version}+${sha}` ||
    metadata.rid !== "osx-arm64" ||
    metadata.protocol !== 1 ||
    typeof metadata.sdk !== "string" ||
    !/^10\.0\.\d+$/.test(metadata.sdk) ||
    typeof metadata.runtime !== "string" ||
    !/^10\.0\.\d+$/.test(metadata.runtime)
  ) {
    throw new Error(`Embedded manifest does not match ${runnerName} for ${version}+${sha}`);
  }
  const identity: unknown = JSON.parse(
    run("python3", ["scripts/package_skua.py", "--smoke", runner]),
  );
  if (
    !isObject(identity) ||
    ["name", "build", "rid", "protocol", "runtime"].some((key) => identity[key] !== metadata[key])
  ) {
    throw new Error("Packaged runner identity does not match the embedded manifest");
  }
  return files;
}

export type Publication = Release & { body: string } & (
    | { nightly: true }
    | { nightly: false; branch: string; step: Plan }
  );

function createDraft(release: Publication) {
  const { slug, version, sha, body, nightly } = release;
  const input = JSON.stringify({
    tag_name: `v${version}`,
    target_commitish: sha,
    name: nightly ? nightlyTitle(version) : `Mira ${version}`,
    body,
    draft: true,
    prerelease: nightly,
  });
  const response = execFileSync(
    "gh",
    ["api", `repos/${slug}/releases`, "--method", "POST", "--input", "-"],
    {
      cwd: root,
      encoding: "utf8",
      input,
    },
  );
  return parseRelease(JSON.parse(response), release);
}

export async function publishAssets(release: Publication) {
  const { slug, remote, sha, version, nightly } = release;
  const tag = `v${version}`;
  const endpoint = `repos/${slug}/releases`;
  run("scripts/package-app", [], true);
  const files = await verifyAssets(release);
  const existing = findRelease(release, nightly ? "resume" : release.step);
  if (existing && !existing.draft) return;
  for (const [name, expected] of files) {
    if ((await fingerprint(expected.file)).sha256 !== expected.sha256) {
      throw new Error(`${name} changed during verification`);
    }
  }
  if (!nightly && release.step === "bump") {
    run("git", ["push", "--quiet", remote, `${sha}:refs/heads/${release.branch}`], true);
  }

  const draft = existing ?? createDraft(release);
  const url = `${endpoint}/${draft.id}`;
  function readDraft() {
    const current = parseRelease(JSON.parse(run("gh", ["api", url])), release);
    if (!current.draft || current.id !== draft.id) {
      throw new Error(`${tag} is no longer this draft`);
    }
    return current;
  }

  function matches(asset: (typeof draft.assets)[number]) {
    const file = files.get(asset.name);
    return (
      file &&
      asset.state === "uploaded" &&
      asset.size === file.size &&
      asset.digest === `sha256:${file.sha256}`
    );
  }

  const missing = new Map(files);
  for (const asset of draft.assets) {
    if (matches(asset)) missing.delete(asset.name);
    else {
      readDraft();
      run("gh", ["api", `${endpoint}/assets/${asset.id}`, "--method", "DELETE"]);
    }
  }
  if (missing.size) {
    readDraft();
    run(
      "gh",
      [
        "release",
        "upload",
        tag,
        "--repo",
        slug,
        ...Array.from(missing.values(), (file) => file.file),
      ],
      true,
    );
  }

  checkTag(remote, tag, sha);
  const uploaded = readDraft();
  if (uploaded.assets.length !== files.size || !uploaded.assets.every(matches)) {
    throw new Error(`Could not verify the complete draft for ${tag}`);
  }
  const response = run("gh", [
    "api",
    url,
    "--method",
    "PATCH",
    "-F",
    "draft=false",
    "-f",
    `make_latest=${!nightly}`,
    ...(nightly ? ["-f", `name=${nightlyTitle(version)}`] : []),
  ]);
  const published = parseRelease(JSON.parse(response), release);
  if (published.draft || published.id !== draft.id || !published.assets.every(matches)) {
    throw new Error(`Could not verify the published release for ${tag}`);
  }
}

async function main(): Promise<void> {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: { notes: { type: "string" }, "dry-run": { type: "boolean", default: false } },
  });
  const [command, version, ...extra] = positionals;
  if (command === "changes" && version === undefined) return changes();
  if (version !== undefined && extra.length === 0 && values.notes) {
    if (command === "publish") return publish(version, values.notes, values["dry-run"]);
    if (command === "ci" && !values["dry-run"]) return ci(version, values.notes);
  }
  throw new Error(usage);
}

if (import.meta.main) {
  try {
    await main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
