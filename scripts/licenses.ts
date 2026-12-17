import { execFileSync, spawnSync } from "node:child_process";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const effect = join(root, "packages", "mira", "node_modules", "effect");

const BUNDLED = [
  { license: "MIT License", user: "effect", path: join(effect, "LICENSE") },
  {
    license: "ISC License",
    user: "Lucide icons",
    path: join(root, "crates", "ui", "assets", "icons", "lucide", "LICENSE"),
  },
  {
    license: "Apache License 2.0 with Swift Runtime Library Exception",
    user: "Swift Argument Parser 0.4.4, embedded by Sparkle BinaryDelta",
    path: join(root, "scripts", "licenses", "swift-argument-parser.txt"),
  },
  {
    license: "SIL Open Font License 1.1",
    user: "Noto Sans, embedded by Ruffle",
    path: join(root, "scripts", "licenses", "noto-sans.txt"),
  },
] as const;

export type Notice = {
  readonly license: string;
  readonly users: readonly string[];
  readonly text: string;
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function dependencyName(crate: unknown): string | null {
  if (!isRecord(crate) || typeof crate.name !== "string" || typeof crate.version !== "string") {
    throw new Error("cargo-about listed a crate without a name and version");
  }
  if (crate.source === null && (crate.name === "mira" || crate.name.startsWith("mira-"))) {
    return null;
  }
  return `${crate.name} ${crate.version}`;
}

export function crateNotices(report: unknown): Notice[] {
  if (!isRecord(report) || !Array.isArray(report.licenses) || !Array.isArray(report.crates)) {
    throw new Error("cargo-about's report has no licenses");
  }
  const notices = report.licenses.flatMap((license: unknown) => {
    if (
      !isRecord(license) ||
      typeof license.name !== "string" ||
      typeof license.text !== "string" ||
      !Array.isArray(license.used_by)
    ) {
      throw new Error("cargo-about listed a malformed license");
    }
    const users = license.used_by
      .map((user: unknown) => dependencyName(isRecord(user) ? user.crate : null))
      .filter((name) => name !== null);
    return users.length ? [{ license: license.name, users, text: license.text }] : [];
  });
  const listed = new Set(notices.flatMap((notice) => notice.users));
  const missing = report.crates
    .map((crate: unknown) => dependencyName(isRecord(crate) ? crate.package : null))
    .filter((name) => name !== null && !listed.has(name));
  if (missing.length) throw new Error(`cargo-about found no license for ${missing.join(", ")}`);
  return notices;
}

export function vendoredNotices(file: string, source: string): Notice[] {
  return [...source.matchAll(/\/\*[\s\S]*?\*\//g)]
    .map(([comment]) => comment)
    .filter((comment) => /copyright/i.test(comment))
    .map((comment) => ({
      license: "Notice vendored in effect",
      users: [file],
      text: comment
        .slice(2, -2)
        .split("\n")
        .map((line) => line.replace(/^\s*\*+ ?/, ""))
        .filter((line) => !/^\/+$/.test(line.trim()))
        .join("\n")
        .trim(),
    }));
}

const BLOCKS: Record<string, boolean> = {
  h1: true,
  h2: true,
  h3: true,
  p: true,
  ul: true,
  li: false,
  div: false,
  details: false,
  summary: false,
};

export function stdNotice(html: string): Notice {
  const body = /<body>([\s\S]*)<\/body>/.exec(html)?.[1];
  if (body === undefined) throw new Error("The Rust standard library's notices have no <body>");
  const decode = (text: string) =>
    text.replace(/&#(\d+);/g, (_, code: string) => String.fromCodePoint(Number(code)));
  const lines: string[] = [];
  let depth = 0;
  let text = "";
  const end = (gap: boolean) => {
    const line = text.replace(/\s+/g, " ").trim();
    if (line) lines.push("  ".repeat(depth) + decode(line));
    if (gap && lines.length > 0 && lines.at(-1) !== "") lines.push("");
    text = "";
  };
  for (const [, pre, close, tag, chars] of body.matchAll(
    /<pre>([\s\S]*?)<\/pre>|<(\/?)(\w+)[^>]*>|([^<]+)/g,
  )) {
    if (pre !== undefined) {
      end(true);
      lines.push(decode(pre.replace(/^\n+/, "").trimEnd()), "");
    } else if (tag !== undefined) {
      const gap = BLOCKS[tag];
      if (gap !== undefined) end(gap);
      if (tag === "div") depth += close ? -1 : 1;
    } else {
      text += chars;
    }
  }
  end(false);
  return { license: "Rust standard library", users: ["std"], text: lines.join("\n").trimEnd() };
}

export function render(notices: readonly Notice[]): string {
  const sections = notices.map(
    ({ license, users, text }) =>
      `## ${license}\n\n${users.map((user) => `- ${user}\n`).join("")}\n\`\`\`\n${text.replaceAll("\r\n", "\n").trimEnd()}\n\`\`\`\n`,
  );
  return [
    "# Third-party licenses\n\nMira includes the following third-party software.\n",
    ...sections,
  ].join("\n");
}

function cargoAbout(): unknown {
  const result = spawnSync(
    "cargo",
    ["about", "generate", "--locked", "--format", "json", "-c", "scripts/licenses/about.toml"],
    { cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  if (result.status !== 0) {
    throw new Error(
      `cargo about failed. Install it with \`cargo install cargo-about --locked --features cli\` if it's missing.\n${result.stderr.trim()}`,
    );
  }
  const stale = result.stderr.split("\n").find((line) => line.includes("failed to validate"));
  if (stale) throw new Error(`Update scripts/licenses/about.toml: ${stale}`);
  return JSON.parse(result.stdout);
}

async function effectNotices(): Promise<Notice[]> {
  const dist = join(effect, "dist");
  const files = (await readdir(dist, { recursive: true }))
    .filter((file) => file.endsWith(".js"))
    .sort();
  const notices = await Promise.all(
    files.map(async (file) =>
      vendoredNotices(`effect/dist/${file}`, await readFile(join(dist, file), "utf8")),
    ),
  );
  return notices.flat();
}

async function main(): Promise<void> {
  const [output, ...extra] = process.argv.slice(2);
  if (output === undefined || extra.length) {
    throw new Error("Usage: node scripts/licenses.ts <output>");
  }
  const sysroot = execFileSync("rustc", ["--print", "sysroot"], { cwd: root, encoding: "utf8" });
  const std = stdNotice(
    await readFile(join(sysroot.trim(), "share", "doc", "rust", "COPYRIGHT-library.html"), "utf8"),
  );
  const bundled = await Promise.all(
    BUNDLED.map(async ({ license, user, path }) => ({
      license,
      users: [user],
      text: await readFile(path, "utf8"),
    })),
  );
  await writeFile(
    output,
    render([...crateNotices(cargoAbout()), std, ...bundled, ...(await effectNotices())]),
  );
}

if (import.meta.main) {
  try {
    await main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
