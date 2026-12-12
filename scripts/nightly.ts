import { appendFile, readFile, writeFile } from "node:fs/promises";
import {
  changelog,
  checkRunnerNotice,
  parseChanges,
  manifestVersion,
  findRelease,
  nightlyTag,
  privateRunner,
  publishAssets,
  releaseCommit,
  run,
  tagCommit,
  withVersion,
  type Publication,
  type Version,
} from "./release.ts";

const stableTag = /^v\d+\.\d+\.\d+$/;
const sixHours = 6 * 60 * 60 * 1000;

type Release = {
  tag_name: string;
  draft: boolean;
  prerelease: boolean;
  published_at: string | null;
  target_commitish: string;
};

type History = { nightly?: Release; stable?: Release; draft?: Release };

const publishedAt = (release: Release | undefined) =>
  release?.published_at ? Date.parse(release.published_at) : -Infinity;

const newest = (current: Release | undefined, release: Release) =>
  current && publishedAt(current) >= publishedAt(release) ? current : release;

export function history(releases: readonly Release[], sha: string): History {
  const found: History = {};
  for (const release of releases) {
    if (release.prerelease && nightlyTag.test(release.tag_name)) {
      if (!release.draft) found.nightly = newest(found.nightly, release);
      else if (release.target_commitish === sha) found.draft ??= release;
    } else if (!release.draft && !release.prerelease && stableTag.test(release.tag_name)) {
      found.stable = newest(found.stable, release);
    }
  }
  return found;
}

export function planNightly(
  base: Version,
  createdAt: string,
  runNumber: string,
  { nightly, stable, draft }: History,
  now: number,
): { skip: string } | { version: string; previous: string | undefined } {
  const next = publishedAt(nightly) + sixHours;
  if (now < next && publishedAt(stable) <= publishedAt(nightly)) {
    return { skip: `Nightly cooldown until ${new Date(next).toISOString()}.` };
  }
  const prefix = `${base.major}.${base.minor}.${base.patch + 1}-nightly.`;
  if (draft && !draft.tag_name.startsWith(`v${prefix}`)) {
    throw new Error(`${draft.tag_name} does not match the nightly base version`);
  }
  const date = new Date(createdAt).toISOString().slice(0, 10).replaceAll("-", "");
  if (!/^[1-9]\d*$/.test(runNumber)) throw new Error("Missing workflow run number");
  return {
    version: draft?.tag_name.slice(1) ?? `${prefix}${date}.${runNumber}`,
    previous: (nightly ?? stable)?.tag_name,
  };
}

function releases(slug: string, sha: string): History {
  const seen: Release[] = [];
  for (let page = 1; ; page++) {
    const batch: Release[] = JSON.parse(
      run("gh", [
        "api",
        `repos/${slug}/releases?page=${page}`,
        "--jq",
        "map({tag_name,draft,prerelease,published_at,target_commitish})",
      ]),
    );
    seen.push(...batch);
    const found = history(seen, sha);
    if ((found.nightly && found.stable) || batch.length < 30) return found;
  }
}

function testedCommit(sha: string): string {
  const subject = run("git", ["log", "-1", "--format=%s", sha]).trim();
  if (!releaseCommit.test(subject)) return sha;
  const files = run("git", ["diff", "--name-only", `${sha}^`, sha])
    .trim()
    .split("\n");
  if (
    !files.every(
      (file) =>
        file === "Cargo.toml" ||
        file === "Cargo.lock" ||
        file === "packages/docs/src/content/docs/changelog.md",
    )
  )
    return sha;
  return run("git", ["rev-parse", `${sha}^`]).trim();
}

async function prepare(slug: string, sha: string) {
  const branch = process.env["GITHUB_REF_NAME"]!;
  const [tip] = run("git", ["ls-remote", "origin", `refs/heads/${branch}`]).split("\t");
  if (tip !== sha) return { skip: `${branch} no longer points to this commit.` };
  if (run("git", ["rev-parse", "HEAD"]).trim() !== sha) {
    throw new Error(`Nightly checkout does not match ${sha}`);
  }
  const tested = testedCommit(sha);
  const [ci]: { databaseId: number; conclusion: string; status: string }[] = JSON.parse(
    run("gh", [
      "run",
      "list",
      "--repo",
      slug,
      "--workflow",
      "ci.yml",
      "--event",
      "push",
      "--commit",
      tested,
      "--branch",
      branch,
      "--limit",
      "1",
      "--json",
      "databaseId,conclusion,status",
    ]),
  );
  if (!ci) return { skip: `No push CI run for ${tested.slice(0, 8)}.` };
  if (ci.conclusion !== "success") {
    return { skip: `Push CI for ${tested.slice(0, 8)} is ${ci.conclusion || ci.status}.` };
  }

  const prior = releases(slug, sha);
  if (
    prior.nightly &&
    (prior.nightly.target_commitish === sha || tagCommit("origin", prior.nightly.tag_name) === sha)
  ) {
    const tag = prior.nightly.tag_name;
    const published = findRelease({
      slug,
      sha,
      version: tag.slice(1),
      remote: "origin",
      nightly: true,
    });
    if (!published || published.draft) throw new Error(`${tag} is no longer published`);
    return { skip: `Already published as ${tag}.` };
  }
  const manifest = await readFile("Cargo.toml", "utf8");
  const base = manifestVersion(manifest);
  const created = run("gh", [
    "api",
    `repos/${slug}/actions/runs/${process.env["GITHUB_RUN_ID"]}`,
    "--jq",
    ".created_at",
  ]).trim();
  const plan = planNightly(base, created, process.env["GITHUB_RUN_NUMBER"]!, prior, Date.now());
  if ("skip" in plan) return plan;
  const { version, previous } = plan;
  // A rerun can pick up a release published after this checkout fetched its tags.
  if (previous) {
    run("git", ["fetch", "--quiet", "origin", `refs/tags/${previous}:refs/tags/${previous}`]);
    const ancestor = run("git", ["merge-base", previous, sha]).trim();
    if (ancestor !== run("git", ["rev-parse", `${previous}^{commit}`]).trim()) {
      return { skip: `${previous} is outside the history of ${branch}.` };
    }
    if (ancestor === sha) {
      if (nightlyTag.test(previous)) {
        throw new Error(`${previous} does not match its release target`);
      }
      return { skip: `Already published as ${previous}.` };
    }
  }
  const range = previous ? `${previous}..${sha}` : sha;
  const changes = parseChanges(
    run("git", ["log", "--no-merges", "--format=%H%x1f%s%x1f%b%x1e", range]),
  );
  if (!changes.length) return { skip: "No changes to release." };
  const body = `Nightly build of ${branch} at ${sha.slice(0, 8)}.\n\n${changelog(changes)}`;
  return { version, manifest, body, licenseRun: tested === sha ? ci.databaseId : "" };
}

async function main() {
  const [mode] = process.argv.slice(2);
  if (mode !== "check" && mode !== "publish") throw new Error("Expected check or publish");
  const slug = process.env["GITHUB_REPOSITORY"];
  const sha = process.env["NIGHTLY_SHA"];
  const event = process.env["GITHUB_EVENT_NAME"];
  if (!slug || !sha || (event !== "schedule" && event !== "workflow_run")) {
    throw new Error("Nightlies require a scheduled or CI workflow run");
  }
  const notice = await readFile("skua/runner-notice.txt", "utf8");
  if (mode === "publish") checkRunnerNotice(notice);
  const plan =
    mode === "check" && privateRunner(notice)
      ? { skip: "The Skua runner has not been cleared for distribution." }
      : await prepare(slug, sha);
  if ("skip" in plan) {
    await appendFile(
      process.env["GITHUB_STEP_SUMMARY"]!,
      `Skipped nightly for \`${sha.slice(0, 8)}\`. ${plan.skip}\n`,
    );
    if (mode === "check") await appendFile(process.env["GITHUB_OUTPUT"]!, "ready=false\n");
    return;
  }
  if (mode === "check") {
    await appendFile(process.env["GITHUB_OUTPUT"]!, `ready=true\nlicense_run=${plan.licenseRun}\n`);
    return;
  }
  const release = {
    slug,
    sha,
    version: plan.version,
    body: plan.body,
    remote: "origin",
    nightly: true,
  } satisfies Publication;
  const existing = findRelease(release);
  if (existing && !existing.draft) return;
  await writeFile("Cargo.toml", withVersion(plan.manifest, plan.version));
  run("cargo", ["update", "--workspace", "--offline", "--quiet"]);
  await publishAssets(release);
}

if (import.meta.main) await main();
