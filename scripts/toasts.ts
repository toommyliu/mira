import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { globSync } from "node:fs";
import { copyFile, mkdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { availableParallelism } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

import { type Shot, catalog, isWeb, root } from "./toasts/catalog.ts";
import { captureWeb } from "./toasts/web.ts";

const run = promisify(execFile);
const MARGIN = 24;
const SCALE = 2;
const THEMES = ["dark", "light"] as const;
const FIRST_TEST = /\n#\[(?:gpui::)?test\]|\n#\[cfg\(test\)\]\nmod tests \{/;
const CALLS = {
  "src/**/*.rs": /\bToast::new\(/g,
  "packages/web/src/**/*.{ts,tsx}": /\btoaster\(|\bremote\.(?:fail|report)\(/g,
};

type Box = [left: number, top: number, width: number, height: number];
type Layout = { window: [width: number, height: number]; cards: Box[] };

async function uncovered(): Promise<string[]> {
  const problems: string[] = [];
  const entries = [
    ...catalog.toasts,
    ...catalog.gaps.map((gap) => ({ ...gap, source: [gap.source] })),
  ];
  for (const { id, source } of entries) {
    for (const { file, text } of source) {
      const code = await readFile(join(root, file), "utf8");
      if (!code.includes(text)) problems.push(`${id}: ${file} no longer says "${text}"`);
    }
  }
  const found: Record<string, number> = {};
  for (const [files, call] of Object.entries(CALLS)) {
    for (const file of globSync(files, { cwd: root })) {
      if (/\/tests?[/.]/.test(file)) continue;
      const code = await readFile(join(root, file), "utf8");
      const calls = code.split(FIRST_TEST)[0]?.match(call)?.length ?? 0;
      if (calls > 0) found[file] = calls;
    }
  }
  for (const file of new Set([...Object.keys(found), ...Object.keys(catalog.callSites)])) {
    const [now, listed] = [found[file] ?? 0, catalog.callSites[file] ?? 0];
    if (now !== listed) {
      problems.push(`${file} raises toasts in ${now} places, and the catalog covers ${listed}`);
    }
  }
  return problems;
}

async function captureApp(): Promise<string> {
  const cargo = spawn("cargo", ["test", "--locked", "snapshot_toast_captures"], {
    cwd: root,
    stdio: "inherit",
  });
  const [code] = await once(cargo, "exit");
  if (code !== 0) throw new Error("The app captures failed");
  const { stdout } = await run("cargo", ["metadata", "--format-version=1", "--no-deps"], {
    cwd: root,
    maxBuffer: 1 << 28,
  });
  return join(JSON.parse(stdout).target_directory, "snapshots");
}

const webp = async (from: string, to: string, options: string[]) => {
  await run("cwebp", ["-quiet", "-metadata", "none", ...options, from, "-o", to]);
  return `data:image/webp;base64,${await readFile(to, "base64")}`;
};

function around({ window, cards }: Layout): Box {
  const left = Math.max(0, Math.floor(Math.min(...cards.map(([x]) => x)) - MARGIN));
  const top = Math.max(0, Math.floor(Math.min(...cards.map(([, y]) => y)) - MARGIN));
  const right = Math.min(
    window[0],
    Math.ceil(Math.max(...cards.map(([x, , w]) => x + w)) + MARGIN),
  );
  const bottom = Math.min(
    window[1],
    Math.ceil(Math.max(...cards.map(([, y, , h]) => y + h)) + MARGIN),
  );
  return [left, top, right - left, bottom - top];
}

async function pack(round: number, folders: { app: string; web: string }, started: number) {
  const out = join(root, "target/toasts");
  const folder = join(out, "rounds", String(round));
  await rm(folder, { recursive: true, force: true });
  await mkdir(folder, { recursive: true });
  const scratch = join(out, "webp");
  await mkdir(scratch, { recursive: true });
  const crops: Record<string, string> = {};
  const windows: Record<string, Record<string, string>> = {};
  const shots: Record<string, Record<string, Shot>> = {};
  const work = catalog.toasts.flatMap((toast) =>
    toast.contexts.map((context) => async () => {
      const name = `toast@${toast.id}@${context}`;
      const from = join(isWeb(toast) ? folders.web : folders.app, name);
      if ((await stat(`${from}.json`)).mtimeMs < started) throw new Error(`${name} is stale`);
      const layout: Layout = JSON.parse(await readFile(`${from}.json`, "utf8"));
      const crop = around(layout);
      (shots[toast.id] ??= {})[context] = { ...layout, crop };
      for (const theme of THEMES) {
        const key = `${toast.id}@${context}@${theme}`;
        const source = `${from}-${theme}.png`;
        const cut = crop.map((side) => String(side * SCALE));
        crops[key] = await webp(source, join(scratch, `${key}-crop.webp`), [
          "-lossless",
          "-crop",
          ...cut,
        ]);
        (windows[context] ??= {})[key] = await webp(source, join(scratch, `${key}.webp`), [
          "-q",
          "82",
        ]);
      }
    }),
  );
  await Promise.all(
    Array.from({ length: availableParallelism() }, async () => {
      for (let job = work.shift(); job !== undefined; job = work.shift()) await job();
    }),
  );
  const { stdout: commit } = await run("git", ["rev-parse", "--short=9", "HEAD"], { cwd: root });
  const { stdout: changes } = await run(
    "git",
    ["status", "--porcelain", "src", "crates", "packages/web"],
    {
      cwd: root,
    },
  );
  const manifest = {
    round,
    taken: new Date(started).toISOString(),
    commit: commit.trim(),
    uncommitted: changes !== "",
    toasts: catalog.toasts.map(({ id, group, when, source }) => ({
      id,
      group,
      when,
      source,
      shots: shots[id],
    })),
    gaps: catalog.gaps,
  };
  const files = {
    "round.json": manifest,
    "crops.json": crops,
    ...Object.fromEntries(
      Object.entries(windows).map(([context, images]) => [`windows-${context}.json`, images]),
    ),
  };
  for (const [name, content] of Object.entries(files)) {
    await writeFile(join(folder, name), JSON.stringify(content));
  }
  await rm(scratch, { recursive: true, force: true });
  await writeFile(join(out, "latest.json"), JSON.stringify({ round }));
  await copyFile(join(import.meta.dirname, "toasts/viewer.html"), join(out, "index.html"));
  return folder;
}

const round = Number(process.argv[2]);
if (!Number.isInteger(round) || round < 1) {
  console.error("Usage: node scripts/toasts.ts <round number>");
  process.exit(1);
}
const problems = await uncovered();
if (problems.length > 0) {
  console.error(`Update scripts/toasts/catalog.json first:\n${problems.join("\n")}`);
  process.exit(1);
}
const started = Date.now();
const web = join(root, "target/toasts/web");
await mkdir(web, { recursive: true });
const [app] = await Promise.all([captureApp(), captureWeb(catalog.toasts.filter(isWeb), web)]);
const folder = await pack(round, { app, web }, started);
const total = catalog.toasts.reduce(
  (sum, { contexts }) => sum + contexts.length * THEMES.length,
  0,
);
console.log(`Round ${round}: ${catalog.toasts.length} toasts, ${total} captures, in ${folder}`);
