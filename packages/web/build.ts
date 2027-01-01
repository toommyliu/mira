import { createHash } from "node:crypto";
import { readFile, readdir, writeFile } from "node:fs/promises";
import { extname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, promisify } from "node:util";
import { brotliCompress, constants, gzip } from "node:zlib";

import { build } from "vite";

const contentTypes: Record<string, { type: string; compress: boolean }> = {
  ".html": { type: "text/html; charset=utf-8", compress: true },
  ".js": { type: "text/javascript; charset=utf-8", compress: true },
  ".css": { type: "text/css; charset=utf-8", compress: true },
  ".svg": { type: "image/svg+xml", compress: true },
  ".json": { type: "application/json", compress: true },
  ".webmanifest": { type: "application/manifest+json", compress: true },
  ".woff2": { type: "font/woff2", compress: false },
  ".png": { type: "image/png", compress: false },
};

const brotli = promisify(brotliCompress);
const gzipped = promisify(gzip);

async function encoded(
  path: string,
  bytes: Buffer,
  compress: boolean,
): Promise<{ gzip?: string; brotli?: string }> {
  if (!compress) return {};
  const [br, gz] = await Promise.all([
    brotli(bytes, {
      params: {
        [constants.BROTLI_PARAM_QUALITY]: constants.BROTLI_MAX_QUALITY,
        [constants.BROTLI_PARAM_SIZE_HINT]: bytes.length,
      },
    }),
    gzipped(bytes, { level: constants.Z_BEST_COMPRESSION }),
  ]);
  const out: { gzip?: string; brotli?: string } = {};
  if (gz.length < bytes.length) {
    await writeFile(`${path}.gz`, gz);
    out.gzip = `${path}.gz`;
  }
  if (br.length < bytes.length) {
    await writeFile(`${path}.br`, br);
    out.brotli = `${path}.br`;
  }
  return out;
}

function bytesOf(path: string | undefined): string {
  return path === undefined ? "None" : `Some(include_bytes!(${JSON.stringify(path)}))`;
}

function digest(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("base64url").slice(0, 22);
}

async function versionIcon(outdir: string): Promise<void> {
  const icon = await readFile(join(outdir, "icon.svg"));
  const asset = `assets/icon-${digest(icon)}.svg`;
  await writeFile(join(outdir, asset), icon);
  for (const name of ["index.html", "manifest.webmanifest"]) {
    const path = join(outdir, name);
    const text = await readFile(path, "utf8");
    await writeFile(path, text.replace('"/icon.svg"', `"/${asset}"`));
  }
}

async function main(): Promise<void> {
  const { values } = parseArgs({
    options: { outdir: { type: "string" }, table: { type: "string" } },
  });
  if (values.outdir === undefined || values.table === undefined) {
    throw new Error("--outdir and --table are required");
  }
  const outdir = resolve(values.outdir);
  await build({
    root: fileURLToPath(new URL(".", import.meta.url)),
    logLevel: "warn",
    build: { outDir: outdir, emptyOutDir: true },
  });
  await versionIcon(outdir);
  const entries = await readdir(outdir, { recursive: true, withFileTypes: true });
  const files = entries
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name))
    .sort();
  const rows: string[] = [];
  for (const path of files) {
    const kind = contentTypes[extname(path)];
    if (kind === undefined) throw new Error(`no content type for ${relative(outdir, path)}`);
    const bytes = await readFile(path);
    const etag = `"${digest(bytes)}"`;
    const variants = await encoded(path, bytes, kind.compress);
    const route = `/${relative(outdir, path).split("\\").join("/")}`;
    rows.push(
      [
        "    Asset {",
        `        path: ${JSON.stringify(route)},`,
        `        content_type: ${JSON.stringify(kind.type)},`,
        `        etag: ${JSON.stringify(etag)},`,
        `        immutable: ${route.startsWith("/assets/")},`,
        `        identity: include_bytes!(${JSON.stringify(path)}),`,
        `        gzip: ${bytesOf(variants.gzip)},`,
        `        brotli: ${bytesOf(variants.brotli)},`,
        "    },",
      ].join("\n"),
    );
  }
  await writeFile(
    values.table,
    `pub(super) static ASSETS: &[Asset] = &[\n${rows.join("\n")}\n];\n`,
  );
}

await main();
