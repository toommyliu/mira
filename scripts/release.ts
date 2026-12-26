import { execFileSync } from "node:child_process";
import { hash } from "node:crypto";
import {
  appendFile,
  mkdtemp,
  readFile,
  rename,
  rm,
  rmdir,
  stat,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export type Version = { readonly major: number; readonly minor: number; readonly patch: number };

export type Change = { readonly sha: string; readonly subject: string; readonly body: string };

export type Repository = { readonly owner: string; readonly name: string };

const root = fileURLToPath(new URL("../", import.meta.url));
const manifestPath = join(root, "Cargo.toml");
const changelogFile = "packages/docs/src/content/docs/changelog.md";
const changelogPath = join(root, changelogFile);
const rootChangelogPath = join(root, "CHANGELOG.md");
const userFacing = [
  "packages/docs/src/content/docs/docs",
  "packages/mira/src",
  "packages/mira/globals.d.ts",
];
const usage = `Usage:
  pnpm release changes
  pnpm release nightly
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

const breaking = "Breaking changes";
const added = "New";
const fixed = "Bugfixes and improvements";
const sections = [breaking, added, fixed];
const revertOf = /^(Revert|Reapply) "(.+)"(?: \(#\d+\))?$/;
const pullRequest = / \(#\d+\)$/;
const longest = 120;
const ruffleUpdate = "- Ruffle is updated for better performance.";
const wording: readonly (readonly [RegExp, string])[] = [
  [/\bMira\b/, "Leave out the app's name"],
  [/\byou(r|rs)?\b/i, 'Say what changed without "you"'],
];
const sentence = String.raw`\S(?:[^.!?]|[.!?](?! ))*\.$`;
const plain = new RegExp(`^- ${sentence}`);
const led = new RegExp(String.raw`^- \*\*[^*]+\.\*\* ${sentence}`);

const guide = `
Write the notes to a file, then check them:
  pnpm release publish <version> --notes <file> --dry-run

Notes say how this release differs from the last one. Most commits get no note. Write one only for
a change in what a player or script author does or sees: a feature to use, behavior that now works
differently, or a fix for a problem that shows up in ordinary use. Leave out fixes for rare inputs
and races, and anything nobody would notice. The release lists every commit under the notes, so
nothing left out is lost.

### ${breaking}
- One sentence on what stops working and what to use instead.

### ${added}
- **Name of a feature that needs setup.** The shortest path to it, using the labels in the app.
- Scripts can <what a script-only feature lets them do>.

### ${fixed}
- One sentence on what a player or script author notices, most noticed first.

A commit marked breaking, like feat!:, goes under ${breaking} when it breaks what the last release
shipped.

Commits often rework a change before it ships. Read the docs and script API diff above to see where
each change ended up, and write one note for that. A commit that changes something added since the
last release belongs in that feature's note, and a change that ends where it started gets none.
Say what changed for the player, never how.
A Ruffle update is always the note "${ruffleUpdate}"`;

const afterPublish = `
The Release workflow has started on the default branch. Follow it with gh run watch.
If only attestation verification fails, rerun that job. The release is already published.
If publication fails, fix the cause and rerun the same publish. It can resume from the release
commit while that commit is the branch tip. If something merged after it, release the next patch version.`;

export function withoutReverts(changes: readonly Change[]) {
  const paired = new Set<Change>();
  const reverted: { readonly original: Change; readonly revert: Change }[] = [];
  for (const [index, revert] of changes.entries()) {
    const [, verb, quoted] = revertOf.exec(revert.subject) ?? [];
    if (quoted === undefined || paired.has(revert)) continue;
    const subject = verb === "Reapply" ? `Revert "${quoted}"` : quoted;
    const original = changes
      .slice(index + 1)
      .find(
        (older) =>
          !paired.has(older) &&
          (older.subject === subject || older.subject.replace(pullRequest, "") === subject),
      );
    if (!original) continue;
    paired.add(revert).add(original);
    reverted.push({ original, revert });
  }
  return { kept: changes.filter((change) => !paired.has(change)), reverted };
}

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
    if (!(line.startsWith("- **") ? led : plain).test(line)) {
      throw new Error(`Each note is "- One sentence." or "- **Lead.** One sentence.": ${line}`);
    }
    if (line.startsWith("- **") && sections[section] !== added) {
      throw new Error(`Only ### ${added} notes lead with bold text: ${line}`);
    }
    if (line.length >= longest)
      throw new Error(`Keep each note under ${longest} characters: ${line}`);
    if (/\bRuffle\b/.test(line) && line !== ruffleUpdate) {
      throw new Error(`Only "${ruffleUpdate}" names Ruffle: ${line}`);
    }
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

export function rootChangelog(docs: string): string {
  return [
    `<!-- Each release writes its notes here and to ${changelogFile}. Pull requests don't edit either file. -->`,
    "",
    "# Changelog",
    "",
    docs.replace(/^---\n[\s\S]*?\n---\n+/, ""),
  ].join("\n");
}

export type Plan = "bump" | "resume";

export const releaseCommit = /^chore: release (\d+\.\d+\.\d+)(?: \(#\d+\))?$/;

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
  const resumable = name === formatVersion(current) && releaseCommit.exec(head)?.[1] === name;
  if (latest === `v${name}`) {
    throw new Error(`${name} is already published. Rerun the original verification job if needed`);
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

type Published = {
  readonly id: number;
  readonly author: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly target: string;
  readonly assets: readonly string[];
};

export function published(slug: string, name: string): Published | null {
  try {
    const view = execFileSync(
      "gh",
      [
        "release",
        "view",
        name,
        "--repo",
        slug,
        "--json",
        "databaseId,author,isDraft,isPrerelease,targetCommitish,assets",
      ],
      { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
    const release: {
      databaseId: number;
      author: { login: string };
      isDraft: boolean;
      isPrerelease: boolean;
      targetCommitish: string;
      assets: readonly { name: string }[];
    } = JSON.parse(view);
    return {
      id: release.databaseId,
      author: release.author.login,
      draft: release.isDraft,
      prerelease: release.isPrerelease,
      target: release.targetCommitish,
      assets: release.assets.map((asset) => asset.name),
    };
  } catch (error) {
    const stderr = String((error as { stderr?: unknown }).stderr ?? "");
    if (stderr.includes("release not found")) return null;
    throw new Error(`Couldn't read release ${name}: ${stderr.trim() || String(error)}`);
  }
}

function fetchCommit(remote: string, ref: string): string {
  run("git", ["fetch", "--quiet", "--no-tags", remote, ref]);
  return run("git", ["rev-parse", "FETCH_HEAD"]).trim();
}

function changesSince(base: string | null, tip: string): Change[] {
  const range = base ? [`^${base}`, tip] : [tip];
  return parseChanges(run("git", ["log", "--no-merges", "--format=%H%x1f%s%x1f%b%x1e", ...range]));
}

async function releaseTarget() {
  const repository = manifestRepository(await readFile(manifestPath, "utf8"));
  const slug = `${repository.owner}/${repository.name}`;
  const branch = run("gh", ["api", `repos/${slug}`, "--jq", ".default_branch"]).trim();
  return { repository, slug, branch };
}

async function context() {
  const { repository, slug, branch } = await releaseTarget();
  const remote = remoteFor(run("git", ["remote", "-v"]), repository);
  const tip = fetchCommit(remote, `refs/heads/${branch}`);
  const tag = latestTag(repository);
  const base = tag ? fetchCommit(remote, `refs/tags/${tag}`) : null;
  return {
    manifest: run("git", ["show", `${tip}:Cargo.toml`]),
    head: run("git", ["log", "-1", "--format=%s", tip]).trim(),
    slug,
    remote,
    branch,
    tip,
    tag,
    base,
    changes: changesSince(base, tip),
  };
}

async function changes(): Promise<void> {
  const { manifest, remote, branch, tip, tag, base, changes } = await context();
  const version = formatVersion(manifestVersion(manifest));
  console.log(`Mira ${version} on ${remote}/${branch}, last release ${tag ?? "none"}`);
  const { kept, reverted } = withoutReverts(changes);
  for (const change of kept) {
    console.log(`\n${change.sha.slice(0, 8)} ${change.subject}`);
    if (change.body) console.log(change.body.replace(/^/gm, "  "));
  }
  if (reverted.length > 0) console.log("\nReverted before this release, so no note:");
  for (const { original, revert } of reverted) {
    const by = revert.sha.slice(0, 8);
    console.log(`  ${original.sha.slice(0, 8)} ${original.subject}, reverted by ${by}`);
  }
  if (base) {
    const range = [base, tip, "--", ...userFacing];
    const stat = run("git", ["diff", "--stat", ...range]).trimEnd();
    console.log(`\nDocs and script API changes since ${tag}:\n${stat || " None"}`);
    if (stat) console.log(`Read the diff with: git diff ${range.join(" ")}`);
  }
  console.log(guide);
}

async function prepare(versionText: string, notesPath: string) {
  const current = await context();
  const { manifest, slug, remote, branch, tip, head, tag } = current;
  const version = parseVersion(versionText);
  const name = `v${formatVersion(version)}`;
  const step = plan(version, manifestVersion(manifest), head, tag);
  const existing = published(slug, name);
  if (existing && !existing.draft) throw new Error(`${name} is already published`);
  if (existing && step === "bump" && !stagedByWorkflow(existing, tip)) {
    throw new Error(`${name} already has a draft. Resolve it or choose a new version`);
  }
  const notes = checkNotes(await readFile(notesPath, "utf8"));
  const body = releaseBody(notes, current.changes);
  const action = step === "resume" ? "Resume" : "Release";
  const at = `${remote}/${branch} at ${tip.slice(0, 8)}`;
  console.log(`${action} ${name} to ${slug} (${at}), previous ${tag ?? "none"}\n`);
  if (!existing || step === "bump") console.log(body);
  return { ...current, version, name, step, existing, notes, body };
}

function dispatch(slug: string, branch: string, ...inputs: string[]) {
  const fields = inputs.flatMap((input) => ["-f", input]);
  run("gh", ["workflow", "run", "release.yml", "--repo", slug, "--ref", branch, ...fields], true);
}

async function nightly(): Promise<void> {
  const { slug, branch } = await releaseTarget();
  dispatch(slug, branch, "channel=nightly");
  console.log(`Requested a nightly of ${slug} on ${branch}, skipping the six-hour cooldown.
Follow it with gh run watch. If push CI is still running, retry after it passes.`);
}

async function publish(versionText: string, notesPath: string, dryRun: boolean): Promise<void> {
  const { slug, branch, version, notes } = await prepare(versionText, notesPath);
  if (dryRun) {
    console.log("\nThe notes pass. Run the same command without --dry-run to start the release.");
    return;
  }
  dispatch(slug, branch, "channel=stable", `version=${formatVersion(version)}`, `notes=${notes}`);
  console.log(afterPublish);
}

function githubApi(
  method: "POST" | "PUT",
  path: string,
  fields: Record<string, string>,
  select: string,
) {
  const args = Object.entries(fields).flatMap(([key, value]) => ["-f", `${key}=${value}`]);
  return execFileSync("gh", ["api", "-X", method, path, ...args, "--jq", select], {
    cwd: root,
    encoding: "utf8",
    stdio: "pipe",
  }).trim();
}

// GitHub signs the squash. Build that exact commit before moving the default branch.
async function squashRelease(slug: string, remote: string, tip: string, version: Version) {
  const title = releaseSubject(version);
  const tree = run("git", ["rev-parse", "HEAD^{tree}"]).trim();
  const base = `mira-release/${formatVersion(version)}-${tip.slice(0, 12)}-${tree.slice(0, 12)}`;
  const head = `${base}-changes`;
  const baseRef = `refs/heads/${base}`;
  const headRef = `refs/heads/${head}`;
  const pulls = `repos/${slug}/pulls`;

  function findPull() {
    const matches: { number: number; head: string; sha: string | null }[] = JSON.parse(
      run("gh", [
        "api",
        `${pulls}?base=${base}&state=all`,
        "--jq",
        `[.[] | select(.head.ref == "${head}" and .head.repo.full_name == "${slug}" and
          .user.login == "github-actions[bot]" and (.merged_at or .state == "open")) |
          {number, head: .head.sha, sha: (if .merged_at then .merge_commit_sha else null end)}]`,
      ]),
    );
    return matches[0];
  }

  const prior = findPull();
  let proposal = prior?.head ?? run("git", ["rev-parse", "HEAD"]).trim();
  let sha = prior?.sha;
  let number = prior?.number;
  let cleanupFailed = false;
  function cleanup() {
    const refs = run("git", ["ls-remote", remote, headRef, baseRef]);
    const deletions = [];
    for (const line of refs.trim().split("\n")) {
      const [oid, ref] = line.split("\t");
      if (
        (ref === headRef && oid === proposal) ||
        (ref === baseRef && (oid === tip || oid === sha))
      ) {
        deletions.push(`--force-with-lease=${ref}:${oid}`, `:${ref}`);
      }
    }
    if (deletions.length) run("git", ["push", "--atomic", remote, ...deletions], true);
  }
  try {
    if (!sha) {
      const pending = run("git", ["ls-remote", remote, headRef]).split("\t")[0];
      if (pending) {
        fetchCommit(remote, pending);
        if (run("git", ["show", "-s", "--format=%P %T", pending]).trim() !== `${tip} ${tree}`) {
          throw new Error(`Unexpected release changes on ${head}`);
        }
        proposal = pending;
      }
      // Empty leases let a retry restore either missing ref without overwriting another commit.
      const leases = [baseRef, headRef].map((ref) => `--force-with-lease=${ref}:`);
      const changes = [`${tip}:${baseRef}`, `${proposal}:${headRef}`];
      run("git", ["push", "--atomic", ...leases, remote, ...changes], true);
      number ??= Number(githubApi("POST", pulls, { title, head, base }, ".number"));
      const squash = {
        sha: proposal,
        merge_method: "squash",
        commit_title: `${title} (#${number})`,
        commit_message: "",
      };
      for (let attempt = 0; ; attempt++) {
        try {
          sha = githubApi("PUT", `${pulls}/${number}/merge`, squash, ".sha");
          break;
        } catch (error) {
          const merged = findPull();
          if (merged?.number === number && merged.sha) {
            sha = merged.sha;
            break;
          }
          // GitHub can return 405 while it computes mergeability for a new PR.
          if (attempt >= 2 || !(error instanceof Error && error.message.includes("HTTP 405")))
            throw error;
          await new Promise((resolve) => setTimeout(resolve, 1000 * (attempt + 1)));
        }
      }
    }
    if (
      !sha ||
      !/^[a-f0-9]{40}$/.test(sha) ||
      fetchCommit(remote, sha) !== sha ||
      run("git", ["show", "-s", "--format=%P %T %s", sha]).trim() !==
        `${tip} ${tree} ${title} (#${number})`
    ) {
      throw new Error(`Unexpected squash commit for ${title}`);
    }
    run("git", ["checkout", "--quiet", "--detach", sha]);
  } finally {
    try {
      cleanup();
    } catch (error) {
      console.warn("Could not remove release branches", error);
      cleanupFailed = true;
    }
  }
  // GitHub may have auto-deleted the head between ls-remote and push.
  if (cleanupFailed) cleanup();
}

async function ci(versionText: string, notesPath: string): Promise<void> {
  if (process.env["GITHUB_ACTIONS"] !== "true") {
    throw new Error("Releases run in the Release workflow. Start one with pnpm release publish");
  }
  const { manifest, slug, remote, branch, tip, tag, version, step, existing, notes, body } =
    await prepare(versionText, notesPath);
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
    await writeFile(rootChangelogPath, rootChangelog(await readFile(changelogPath, "utf8")));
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
      rootChangelogPath,
    ]);
    await squashRelease(slug, remote, tip, version);
  }
  const sha = run("git", ["rev-parse", "HEAD"]).trim();
  const tagName = `v${formatVersion(version)}`;
  const [target] = run("git", ["ls-remote", remote, `refs/tags/${tagName}`]).split("\t");
  if (target && target !== sha) throw new Error(`${tagName} points to another commit`);
  const { owner, name } = manifestRepository(manifest);
  const query = `query($owner: String!, $name: String!, $sha: GitObjectID!) {
      repository(owner: $owner, name: $name) {
        object(oid: $sha) {
          ... on Commit { signature { ... on GpgSignature { isValid wasSignedByGitHub } } }
        }
      }
    }`;
  const signed = githubApi(
    "POST",
    "graphql",
    { query, owner, name, sha },
    ".data.repository.object.signature | .isValid and .wasSignedByGitHub",
  );
  if (signed !== "true") throw new Error(`Missing GitHub signature on ${sha}`);
  await publishAssets(slug, sha, formatVersion(version), body, existing, {
    kind: "stable",
    step,
    base: step === "bump" ? tip : run("git", ["rev-parse", "HEAD^"]).trim(),
    previous: tag,
    remote,
    branch,
  });
}

async function deltaAsset(slug: string, tag: string, zip: string, out: string) {
  const app = join(zip, "Mira.app");
  const previous = join(zip, "previous");
  const base = join(previous, "Mira.app");
  const tool = "Contents/MacOS/BinaryDelta";
  const patched = join(zip, "patched.app");
  const name = `Mira-from-${tag.slice(1)}.delta`;
  const patch = join(zip, name);
  run("gh", [
    "release",
    "download",
    tag,
    "--repo",
    slug,
    "--pattern",
    "Mira.zip",
    "--dir",
    previous,
  ]);
  run("ditto", ["-x", "-k", join(previous, "Mira.zip"), previous]);
  const installedTool = join(base, tool);
  if (!(await stat(installedTool, { throwIfNoEntry: false }))?.isFile()) return;
  // Verify with the same BinaryDelta clients run without executing a downloaded binary in CI.
  if (!(await readFile(join(app, tool))).equals(await readFile(installedTool))) return;
  const plist = join(base, "Contents/Info.plist");
  if (
    run("plutil", ["-extract", "MiraReleaseVersion", "raw", "-o", "-", plist]).trim() !==
    tag.slice(1)
  ) {
    throw new Error(`Wrong base version for ${tag}`);
  }
  run(join(app, tool), ["create", "--version=4", base, app, patch]);
  if ((await stat(patch)).size >= (await stat(join(out, "Mira.zip"))).size) return;
  run(join(app, tool), ["apply", base, patched, patch]);
  run("diff", ["-qr", app, patched]);
  run("codesign", ["--verify", "--deep", "--strict", patched]);
  await rename(patch, join(out, name));
  return name;
}

async function packageApp(
  version: string,
  sha: string,
  slug: string,
  previous: string | null,
  runtime: string,
) {
  run("scripts/package-app", [], true);
  const out = join(root, "target/releases", version);
  const zip = await mkdtemp(join(out, ".mira-zip-"));
  const dmg = await mkdtemp(join(tmpdir(), "mira-dmg-"));
  try {
    run("ditto", ["-x", "-k", join(out, "Mira.zip"), zip]);
    run("hdiutil", ["attach", "-readonly", "-nobrowse", "-mountpoint", dmg, join(out, "Mira.dmg")]);
    try {
      for (const folder of [zip, dmg]) {
        const app = join(folder, "Mira.app");
        const runner = join(app, "Contents/Resources/skua");
        run("codesign", ["--verify", "--deep", "--strict", app]);
        const plist = join(app, "Contents/Info.plist");
        if (
          run("plutil", ["-extract", "MiraReleaseVersion", "raw", "-o", "-", plist]).trim() !==
          version
        ) {
          throw new Error(`Expected Mira ${version} in ${app}`);
        }
        const identity: unknown = JSON.parse(
          run("scripts/smoke-skua", [runner, join(out, runtime)]),
        );
        if (
          typeof identity !== "object" ||
          !identity ||
          !("build" in identity) ||
          identity.build !== `${version}+${sha}`
        ) {
          throw new Error(`Wrong Skua build in ${app}`);
        }
      }
    } finally {
      run("hdiutil", ["detach", dmg]);
    }
    if (previous) {
      try {
        return await deltaAsset(slug, previous, zip, out);
      } catch (error) {
        console.warn(`Skipping delta from ${previous}`, error);
      }
    }
  } finally {
    await rm(zip, { recursive: true, force: true });
    await rmdir(dmg);
  }
}

export function nightlyTitle(version: string): string {
  const { date, run } = nightlyBuild(version);
  return `Mira Nightly #${run} · ${date}`;
}

function stagedByWorkflow(release: Published, base: string) {
  return release.draft && release.author === "github-actions[bot]" && release.target === base;
}

function createDraft(
  slug: string,
  version: string,
  target: string,
  nightly: boolean,
  body: string,
) {
  const input = JSON.stringify({
    tag_name: `v${version}`,
    target_commitish: target,
    draft: true,
    prerelease: nightly,
    name: nightly ? nightlyTitle(version) : `Mira ${version}`,
    body,
  });
  const id = execFileSync("gh", ["api", `repos/${slug}/releases`, "--input", "-", "--jq", ".id"], {
    cwd: root,
    encoding: "utf8",
    input,
  });
  return Number(id);
}

export async function publishAssets(
  slug: string,
  sha: string,
  version: string,
  body: string,
  existing: Published | null,
  channel: (
    | { kind: "stable"; remote: string; branch: string; base: string; step: Plan }
    | { kind: "nightly" }
  ) & {
    previous: string | null;
  },
): Promise<void> {
  const name = `v${version}`;
  const nightly = channel.kind === "nightly";
  const pin: unknown = JSON.parse(await readFile(join(root, "skua/runtime.json"), "utf8"));
  if (!pin || typeof pin !== "object" || !("version" in pin) || typeof pin.version !== "string") {
    throw new Error("Missing Skua runtime version");
  }
  const runtime = `dotnet-runtime-${formatVersion(parseVersion(pin.version))}-osx-arm64.tar.gz`;
  const assets = ["Mira.dmg", "Mira.zip", runtime];
  if (existing && !existing.draft) throw new Error(`${name} is already published`);
  const deltas = existing?.assets.filter((asset) => !assets.includes(asset)) ?? [];
  if (
    (existing && existing.prerelease !== nightly) ||
    deltas.some((asset) => !/^Mira-from-\d+\.\d+\.\d+(-nightly\.\d{8}\.\d+)?\.delta$/.test(asset))
  ) {
    throw new Error(`${name} has an unexpected channel or release assets`);
  }
  if (
    existing &&
    existing.target !== sha &&
    (nightly || !stagedByWorkflow(existing, channel.base))
  ) {
    throw new Error(`${name} targets another commit`);
  }
  function checkTag() {
    const remote = nightly ? "origin" : channel.remote;
    const ref = run("git", ["ls-remote", remote, `refs/tags/${name}`]).trim();
    if (ref && ref.split("\t")[0] !== sha) throw new Error(`${name} points to another commit`);
  }
  checkTag();

  const delta = await packageApp(version, sha, slug, channel.previous, runtime);
  if (delta) assets.push(delta);
  const out = join(root, "target", "releases", version);
  const digests: Record<string, string> = {};
  for (const asset of assets) {
    digests[asset] = `sha256:${hash("sha256", await readFile(join(out, asset)))}`;
  }

  // GitHub requires an existing commit for the draft. Push the version bump only after all uploads pass.
  const target = existing?.target ?? (nightly ? sha : channel.base);
  const id = existing?.id ?? createDraft(slug, version, target, nightly, body);
  const endpoint = `repos/${slug}/releases/${id}`;
  function readRelease(): {
    id: number;
    tag_name: string;
    target_commitish: string;
    draft: boolean;
    prerelease: boolean;
    assets: { name: string; state: string; digest: string | null }[];
  } {
    return JSON.parse(run("gh", ["api", endpoint]));
  }
  function matches(release: ReturnType<typeof readRelease>, draft: boolean) {
    return (
      release.id === id &&
      release.tag_name === name &&
      release.draft === draft &&
      release.target_commitish === (draft ? target : sha) &&
      release.prerelease === nightly &&
      release.assets.length === assets.length &&
      release.assets.every(
        (asset) => asset.state === "uploaded" && asset.digest === digests[asset.name],
      )
    );
  }
  try {
    const files = assets.map((asset) => join(out, asset));
    run("gh", ["release", "upload", name, "--repo", slug, "--clobber", ...files], true);
    for (const stale of deltas.filter((asset) => asset !== delta)) {
      run("gh", ["release", "delete-asset", name, stale, "--repo", slug, "--yes"], true);
    }
    // A retry after the push keeps the draft's notes, so save revisions before pushing.
    if (!nightly && existing && channel.step === "bump") {
      execFileSync("gh", ["api", endpoint, "-X", "PATCH", "--input", "-", "--silent"], {
        cwd: root,
        input: JSON.stringify({ tag_name: name, body }),
      });
    }
    if (!matches(readRelease(), true))
      throw new Error(`${name} draft does not match the packaged release`);
    checkTag();
    const flags = nightly ? ["--prerelease", "--latest=false"] : ["--latest"];
    if (!nightly) {
      run("git", ["push", "--quiet", channel.remote, `HEAD:refs/heads/${channel.branch}`], true);
    }
    // Publication can succeed even if both the response and the recovery read are lost.
    const release = JSON.stringify({ tag: name, sha, assets: digests });
    await appendFile(process.env["GITHUB_OUTPUT"]!, `release=${release}\n`);
    run(
      "gh",
      ["release", "edit", name, "--repo", slug, "--target", sha, "--draft=false", ...flags],
      true,
    );
  } catch (error) {
    let confirmed = false;
    try {
      const release = readRelease();
      confirmed = matches(release, false);
      if (!existing && release.id === id && release.draft) {
        run("gh", ["api", "-X", "DELETE", endpoint], true);
      }
    } catch (recoveryError) {
      console.warn(`Couldn't recover ${name}`, recoveryError);
    }
    if (!confirmed) throw error;
  }
}

async function main(): Promise<void> {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: { notes: { type: "string" }, "dry-run": { type: "boolean", default: false } },
  });
  const [command, version, ...extra] = positionals;
  if (command === "changes" && version === undefined) return changes();
  if (
    command === "nightly" &&
    version === undefined &&
    values.notes === undefined &&
    !values["dry-run"]
  ) {
    return nightly();
  }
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
