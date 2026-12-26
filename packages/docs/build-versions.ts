import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { existsSync, globSync, readFileSync, statSync } from "node:fs";
import {
  cp,
  mkdir,
  mkdtempDisposable,
  readFile,
  readdir,
  rename,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

import {
  formatVersion,
  isNewer,
  manifestRepository,
  manifestVersion,
  nightlyTag,
  parseVersion,
  releaseSubject,
} from "../../scripts/release.ts";
import {
  BUILD_ENV,
  type Build,
  nightlyBase,
  type NightlyBuild,
  type ReleaseTarget,
  type Unreleased,
  type Version,
} from "./src/version.ts";

export type Release = { readonly tag: string; readonly ref: string };

type Nightly = Version & { readonly ref: null };
type Shared = Pick<Build, "versions" | "unreleased">;

const docs = fileURLToPath(new URL(".", import.meta.url));
const root = join(docs, "..", "..");
const stableTag = /^v\d+\.\d+\.\d+$/;
const changelog = "src/content/docs/changelog.md";
const taggedInputs = [
  "package.json",
  "packages/docs/src/content",
  "packages/mira/src",
  "packages/mira/package.json",
  "packages/mira/tsconfig.json",
  "script-packages",
];

export function plan(releases: readonly Release[]): [Nightly, ...ReleaseTarget[]] {
  const stable = releases.toSorted((a, b) =>
    isNewer(parseVersion(a.tag.slice(1)), parseVersion(b.tag.slice(1))) ? -1 : 1,
  );
  return [
    { label: "Nightly", base: nightlyBase, ref: null },
    ...stable.map((release, index) => ({
      label: release.tag,
      base: index === 0 ? "/" : `/${release.tag}/`,
      ref: release.ref,
    })),
  ];
}

const run = promisify(execFile);

async function git(...args: string[]): Promise<string> {
  const { stdout } = await run("git", args, { cwd: root });
  return stdout.trim();
}

async function releases(): Promise<Release[]> {
  const tags = async () => {
    const list = await git("tag", "--list", "v*", "--format=%(objectname) %(refname:strip=2)");
    return list.split("\n").flatMap((line) => {
      const [ref, tag] = line.split(" ");
      return tag && ref && stableTag.test(tag) ? [{ tag, ref }] : [];
    });
  };
  if ((await git("rev-parse", "--is-shallow-repository")) === "true") {
    await git("fetch", "--quiet", "--unshallow", "--tags", "origin");
  }
  let found = await tags();
  if (found.length === 0) {
    await git("fetch", "--quiet", "--tags", "origin");
    found = await tags();
  }
  const current = manifestVersion(await readFile(join(root, "Cargo.toml"), "utf8"));
  const tag = `v${formatVersion(current)}`;
  if (!found.some((release) => release.tag === tag)) {
    const subject = releaseSubject(current).replaceAll(".", "\\.");
    const ref = await git("log", "-1", "-E", "--format=%H", `--grep=^${subject}( \\(#[0-9]+\\))?$`);
    if (ref !== "") found.push({ tag, ref });
  }
  if (found.length === 0) throw new Error("No release tags found to build docs for");
  return found;
}

export async function unreleased(latest: ReleaseTarget, cwd = root): Promise<Unreleased> {
  const tags = await git(
    "-C",
    cwd,
    "tag",
    "--list",
    "v*-nightly.*",
    "--merged",
    "HEAD",
    "--no-merged",
    latest.ref,
    "--sort=version:refname",
  );
  const shipped = [latest.ref];
  const builds: NightlyBuild[] = [];
  for (const tag of tags.split("\n")) {
    if (!nightlyTag.test(tag)) continue;
    const ref = `refs/tags/${tag}`;
    const log = await git("-C", cwd, "log", "--no-merges", "--format=%s", ref, "--not", ...shipped);
    builds.push({ version: tag.slice(1), subjects: log ? log.split("\n") : [] });
    shipped.push(ref);
  }
  return { since: latest.label.slice(1), builds: builds.reverse() };
}

const astro = join(docs, "node_modules", ".bin", "astro");
// Scratch Astro projects resolve their dependencies through this node_modules directory.
const cache = join(docs, "node_modules", ".cache", "mira-docs");

async function render(cwd: string, build: Build, out: string): Promise<void> {
  const child = spawn(astro, ["build", "--force", "--outDir", out], {
    cwd,
    env: { ...process.env, NODE_ENV: "production", [BUILD_ENV]: JSON.stringify(build) },
    stdio: ["ignore", "inherit", "inherit"],
  });
  const [code] = await once(child, "exit");
  if (code !== 0) throw new Error(`Astro failed to build ${build.base}`);
}

function rendererFiles() {
  const paths = globSync(["packages/docs/{src,public}/**/*", "packages/docs/*.{ts,json}"], {
    cwd: root,
    withFileTypes: true,
    exclude: ["packages/docs/src/content/**"],
  })
    .filter((entry) => entry.isFile())
    .map((entry) => relative(root, join(entry.parentPath, entry.name)));
  paths.push(
    "assets/icon.png",
    "scripts/release.ts",
    "scripts/nightly.ts",
    "packages/mira/src/modules.ts",
    `packages/docs/${changelog}`,
  );
  const files = paths.sort().map((path) => ({ path, data: readFileSync(join(root, path)) }));
  const { owner, name } = manifestRepository(readFileSync(join(root, "Cargo.toml"), "utf8"));
  files.push({
    path: "Cargo.toml",
    data: Buffer.from(`[package]\nrepository = "https://github.com/${owner}/${name}"\n`),
  });
  return files;
}

async function buildRelease(
  target: ReleaseTarget,
  shared: Shared,
  files: ReturnType<typeof rendererFiles>,
  scratch: string,
) {
  console.info(`Building ${target.label} at ${target.base}`);
  // Astro writes its content store under the project root. Keep it separate from the live server.
  const cwd = join(scratch, "packages", "docs");
  for (const { path, data } of files) {
    const dest = join(scratch, path);
    await mkdir(dirname(dest), { recursive: true });
    await writeFile(dest, data);
  }

  // TypeDoc skips exports from sources under node_modules.
  await using source = await mkdtempDisposable(join(tmpdir(), "mira-docs-"));
  const present = await git("ls-tree", "--name-only", target.ref, "--", ...taggedInputs);
  const archive = join(scratch, "source.tar");
  await git("archive", `--output=${archive}`, target.ref, "--", ...present.split("\n"));
  await run("tar", ["-xf", archive, "-C", source.path]);
  for (const file of ["reference.tsconfig.json", changelog]) {
    await cp(join(cwd, file), join(source.path, "packages", "docs", file));
  }
  await symlink(
    join(root, "packages", "mira", "node_modules"),
    join(source.path, "packages", "mira", "node_modules"),
  );

  const out = join(scratch, "out");
  await render(cwd, { ...shared, source: source.path, base: target.base }, out);
  return out;
}

export function cachedSite(base: string, dir: string, build: (scratch: string) => Promise<string>) {
  const index = join(dir, "index.html");
  let building: Promise<void> | undefined;
  async function publish() {
    await mkdir(dirname(dir), { recursive: true });
    await using scratch = await mkdtempDisposable(join(dirname(dir), `build-${process.pid}-`));
    const out = await build(scratch.path);
    try {
      await rename(out, dir);
    } catch (error) {
      if (!existsSync(index)) throw error;
    }
  }
  async function ensure() {
    if (existsSync(index)) return;
    building ??= publish().finally(() => {
      building = undefined;
    });
    await building;
  }
  return { base, dir, ensure };
}

export function releaseSites(targets: readonly ReleaseTarget[], shared: Shared) {
  const files = rendererFiles();
  const hash = createHash("sha256").update(process.version).update(JSON.stringify(shared));
  hash.update(readFileSync(join(root, "pnpm-lock.yaml")));
  for (const { path, data } of files) hash.update(path).update("\0").update(data).update("\0");
  return targets.map((target) => {
    const key = hash.copy().update(JSON.stringify(target)).digest("hex");
    return cachedSite(target.base, join(cache, key), (scratch) =>
      buildRelease(target, shared, files, scratch),
    );
  });
}

function running(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    if (error instanceof Error && "code" in error) {
      if (error.code === "ESRCH") return false;
      if (error.code === "EPERM") return true;
    }
    throw error;
  }
}

export async function pruneCache(root: string, sites: readonly { dir: string }[]) {
  const keys = new Set(sites.map(({ dir }) => basename(dir)));
  // A running dev server can still need assets from a previous render.
  for (const key of keys) {
    await mkdir(join(root, `use-${process.pid}-${key}`), { recursive: true });
  }
  const stale: string[] = [];
  for (const name of await readdir(root)) {
    const owner = /^(?:use|build)-(\d+)-(.+)$/.exec(name);
    if (owner && running(Number(owner[1]))) {
      if (name.startsWith("use-")) keys.add(owner[2]);
    } else {
      stale.push(name);
    }
  }
  for (const name of stale) {
    if (!keys.has(name)) await rm(join(root, name), { recursive: true, force: true });
  }
}

export async function prepareReleases(targets: readonly ReleaseTarget[], shared: Shared) {
  const sites = releaseSites(targets, shared);
  await pruneCache(cache, sites);
  return sites;
}

const devPaths = [
  nightlyBase,
  "/@",
  "/__",
  "/src/",
  "/node_modules/",
  "/.well-known/",
  "/apple-touch-icon",
];

export async function releaseFile(sites: readonly ReturnType<typeof cachedSite>[], path: string) {
  const route = path + "/";
  if (devPaths.some((prefix) => route.startsWith(prefix))) return;
  if (path === "/favicon.ico" || path.split("/").includes("..")) return;
  if (path.startsWith("/_astro/")) {
    for (const site of sites) {
      const file = join(site.dir, path);
      if (statSync(file, { throwIfNoEntry: false })?.isFile()) return file;
    }
    return;
  }

  const site = sites.find(({ base }) => base !== "/" && route.startsWith(base)) ?? sites[0];
  if (!site) return;
  await site.ensure();
  const requested = join(site.dir, path.slice(site.base.length));
  const stat = statSync(requested, { throwIfNoEntry: false });
  if (stat?.isFile()) return requested;
  if (stat?.isDirectory()) {
    const index = join(requested, "index.html");
    if (existsSync(index)) return index;
  }
}

async function buildAll(released: readonly ReleaseTarget[], shared: Shared): Promise<void> {
  const dist = join(docs, "dist");
  await rm(dist, { recursive: true, force: true });
  const nightly = join(dist, nightlyBase);
  await render(docs, { ...shared, source: root, base: nightlyBase }, nightly);
  await rename(join(nightly, "_astro"), join(dist, "_astro"));
  for (const site of await prepareReleases(released, shared)) {
    await site.ensure();
    const assets = join(site.dir, "_astro");
    await cp(assets, join(dist, "_astro"), { recursive: true });
    await cp(site.dir, join(dist, site.base), {
      recursive: true,
      filter: (path) => path !== assets,
    });
  }
}

async function main(): Promise<void> {
  const [mode, ...args] = process.argv.slice(2);
  const targets = plan(await releases());
  const [live, ...released] = targets;
  const latest = released[0];
  if (latest === undefined) throw new Error("Missing the newest release");
  const versions = targets.map(({ label, base }) => ({ label, base }));
  const shared = { versions, unreleased: await unreleased(latest) };
  if (mode === "cache-key") {
    const hash = createHash("sha256");
    for (const site of releaseSites(released, shared)) hash.update(basename(site.dir));
    console.info(hash.digest("hex"));
    return;
  }
  if (mode !== "dev") return buildAll(released, shared);
  const build: Build = { ...shared, source: root, base: live.base, releases: released };
  const server = spawn(astro, ["dev", ...args], {
    cwd: docs,
    env: { ...process.env, [BUILD_ENV]: JSON.stringify(build) },
    stdio: "inherit",
  });
  server.on("exit", (code) => process.exit(code ?? 1));
}

if (import.meta.main) await main();
