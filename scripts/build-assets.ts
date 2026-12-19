import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  type Stats,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";

export const assets = [
  {
    name: "runtime",
    dependencies: "packages/mira/node_modules",
    builder: "scripts/build-runtime.ts",
    outputs: {
      outdir: "mira",
      table: "runtime_assets.rs",
      types: "types",
      "types-table": "script_types.rs",
    },
  },
  {
    name: "web",
    dependencies: "packages/web/node_modules",
    builder: "packages/web/build.ts",
    outputs: { outdir: "web", table: "web_assets.rs" },
  },
] as const;

type Asset = (typeof assets)[number];
type Fingerprint = { key: string; mtimeMs: number };

function* entries(paths: string[]): Generator<{ path: string; stat: Stats }> {
  for (const path of paths) {
    const stat = statSync(path);
    yield { path, stat };
    if (stat.isDirectory()) {
      for (const file of readdirSync(path).sort()) yield* entries([join(path, file)]);
    }
  }
}

function digest(paths: string[], seed = "", mtimeMs = 0): Fingerprint {
  const hash = createHash("sha256").update(seed);
  for (const { path, stat } of entries(paths)) {
    mtimeMs = Math.max(mtimeMs, stat.mtimeMs);
    if (stat.isDirectory()) continue;
    const data = readFileSync(path);
    hash.update(path).update("\0").update(String(data.length)).update("\0").update(data);
  }
  return { key: hash.digest("hex"), mtimeMs };
}

function inputs(name: Asset["name"] | "shared", shared?: Fingerprint): Fingerprint {
  const list = readFileSync(`scripts/asset-inputs/${name}`, "utf8");
  return digest(list.trim().split("\n"), shared?.key, shared?.mtimeMs);
}

export function outputManifest(asset: Asset, dir: string, key: string) {
  const path = join(dir, `${asset.name}.manifest`);
  const files = Object.values(asset.outputs).map((file) => join(dir, file));
  return {
    paths: [path, ...files],
    valid: () =>
      existsSync(path) &&
      files.every(existsSync) &&
      readFileSync(path, "utf8") === digest(files, key).key,
    invalidate: () => rmSync(path, { force: true }),
    save: () => writeFileSync(path, digest(files, key).key),
  };
}

function build({ name, dependencies, builder, outputs }: Asset, dir: string) {
  if (!existsSync(dependencies)) {
    throw new Error(
      `@mira/${name} needs its JavaScript dependencies. Run pnpm install, then build again.`,
    );
  }
  mkdirSync(dir, { recursive: true });
  const args = Object.entries(outputs).flatMap(([flag, file]) => [`--${flag}`, join(dir, file)]);
  execFileSync(process.execPath, [builder, ...args], { stdio: "inherit" });
}

function buildForCargo(asset: Asset, { key, mtimeMs }: Fingerprint, out: string, dir: string) {
  const manifest = outputManifest(asset, dir, key);
  if (!manifest.valid()) {
    manifest.invalidate();
    build(asset, dir);
    manifest.save();
    // Cargo compares watched files to the start of the build script.
    for (const { path, stat } of entries(manifest.paths)) {
      utimesSync(path, stat.atime, mtimeMs / 1000);
    }
  }
  for (const path of manifest.paths) console.info(`cargo::rerun-if-changed=${path}`);
  if (dir === out) return;
  for (const file of Object.values(asset.outputs)) {
    if (!file.endsWith(".rs")) continue;
    const dest = join(out, file);
    cpSync(join(dir, file), dest, { preserveTimestamps: true });
    console.info(`cargo::rerun-if-changed=${dest}`);
  }
}

function main() {
  const [command = "build", ...extra] = process.argv.slice(2);
  if (extra.length) throw new Error(`Unexpected argument: ${extra[0]}`);
  const out = process.env.OUT_DIR;
  const cache = process.env.MIRA_ASSET_CACHE;
  const shared = inputs("shared");
  const missing: string[] = [];
  for (const asset of assets) {
    const source = inputs(asset.name, shared);
    const dir = cache ? resolve(cache, asset.name) : out;
    switch (command) {
      case "keys":
        console.info(`${asset.name}=${source.key}`);
        break;
      case "missing":
        if (!dir) throw new Error("OUT_DIR or MIRA_ASSET_CACHE is required");
        if (!outputManifest(asset, dir, source.key).valid())
          missing.push(`--filter @mira/${asset.name}`);
        break;
      case "build":
        if (!out) throw new Error("OUT_DIR is required");
        buildForCargo(asset, source, out, dir ?? out);
        break;
      default:
        throw new Error(`Unknown asset command: ${command}`);
    }
  }
  if (command === "missing") console.info(`filters=${missing.join(" ")}`);
}

if (import.meta.main) main();
