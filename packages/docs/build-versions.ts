import { execFileSync, spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, rm, symlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import {
  formatVersion,
  isNewer,
  manifestVersion,
  parseVersion,
  releaseSubject,
} from "../../scripts/release.ts";
import { BUILD_ENV, type Build, type Version } from "./src/version.ts";

export type Release = { readonly tag: string; readonly ref: string };

export type Target = Version & { readonly ref: string | null };

const docs = fileURLToPath(new URL(".", import.meta.url));
const root = join(docs, "..", "..");
const stableTag = /^v\d+\.\d+\.\d+$/;
const changelog = "src/content/docs/changelog.md";
const inputs = [
  "package.json",
  "packages/docs/src/content",
  "packages/mira/src",
  "packages/mira/package.json",
  "packages/mira/tsconfig.json",
  "script-packages",
];

export function plan(releases: readonly Release[]): Target[] {
  const stable = releases.toSorted((a, b) =>
    isNewer(parseVersion(a.tag.slice(1)), parseVersion(b.tag.slice(1))) ? -1 : 1,
  );
  return [
    { label: "Nightly", base: "/nightly/", ref: null },
    ...stable.map((release, index) => ({
      label: release.tag,
      base: index === 0 ? "/" : `/${release.tag}/`,
      ref: release.ref,
    })),
  ];
}

function git(...args: string[]): string {
  return execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
}

async function releases(): Promise<Release[]> {
  const tags = () =>
    git("tag", "--list", "v*")
      .split("\n")
      .filter((tag) => stableTag.test(tag));
  if (git("rev-parse", "--is-shallow-repository") === "true") {
    git("fetch", "--quiet", "--unshallow", "--tags", "origin");
  } else if (tags().length === 0) {
    git("fetch", "--quiet", "--tags", "origin");
  }
  const found = tags().map((tag) => ({ tag, ref: tag }));
  const current = manifestVersion(await readFile(join(root, "Cargo.toml"), "utf8"));
  const tag = `v${formatVersion(current)}`;
  if (!found.some((release) => release.tag === tag)) {
    const subject = releaseSubject(current).replaceAll(".", "\\.");
    const ref = git("log", "-1", "--format=%H", `--grep=^${subject}$`);
    if (ref !== "") found.push({ tag, ref });
  }
  if (found.length === 0) throw new Error("No release tags found to build docs for");
  return found;
}

async function checkout(ref: string, scratch: string): Promise<string> {
  const dir = await mkdtemp(join(scratch, "source-"));
  const present = inputs.filter((path) => git("ls-tree", "--name-only", ref, "--", path) !== "");
  const archive = join(scratch, "source.tar");
  git("archive", `--output=${archive}`, ref, "--", ...present);
  execFileSync("tar", ["-xf", archive, "-C", dir]);
  await mkdir(join(dir, "packages", "docs"), { recursive: true });
  await cp(
    join(docs, "reference.tsconfig.json"),
    join(dir, "packages", "docs", "reference.tsconfig.json"),
  );
  await cp(join(docs, changelog), join(dir, "packages", "docs", changelog));
  await symlink(
    join(root, "packages", "mira", "node_modules"),
    join(dir, "packages", "mira", "node_modules"),
  );
  return dir;
}

const astro = join(docs, "node_modules", ".bin", "astro");

async function buildAll(
  targets: readonly Target[],
  versions: readonly Version[],
  dist: string,
): Promise<void> {
  const scratch = await mkdtemp(join(tmpdir(), "mira-docs-"));
  try {
    await rm(dist, { recursive: true, force: true });
    for (const [index, target] of targets.entries()) {
      const source = target.ref === null ? root : await checkout(target.ref, scratch);
      const build: Build = { source, base: target.base, versions };
      const out = join(scratch, `out-${index}`);
      console.log(`Building ${target.label} at ${target.base}`);
      execFileSync(astro, ["build", "--force", "--outDir", out], {
        cwd: docs,
        env: { ...process.env, [BUILD_ENV]: JSON.stringify(build) },
        stdio: ["ignore", "inherit", "inherit"],
      });
      const assets = join(out, "_astro");
      await cp(assets, join(dist, "_astro"), { recursive: true });
      await cp(out, join(dist, target.base), {
        recursive: true,
        filter: (path) => path !== assets,
      });
    }
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}

async function main(): Promise<void> {
  const [mode, ...args] = process.argv.slice(2);
  const targets = plan(await releases());
  const versions = targets.map(({ label, base }) => ({ label, base }));
  if (mode !== "dev") return buildAll(targets, versions, join(docs, "dist"));
  const [live, ...released] = targets;
  if (live === undefined) throw new Error("Missing the nightly version");
  const served = join(docs, "node_modules", ".cache", "mira-docs-releases");
  await buildAll(released, versions, served);
  const build: Build = { source: root, base: live.base, versions, releases: served };
  const server = spawn(astro, ["dev", ...args], {
    cwd: docs,
    env: { ...process.env, [BUILD_ENV]: JSON.stringify(build) },
    stdio: "inherit",
  });
  server.on("exit", (code) => process.exit(code ?? 1));
}

if (import.meta.main) await main();
