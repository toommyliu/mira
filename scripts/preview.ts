import { copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import { formatVersion, manifestRepository, manifestVersion, run, withVersion } from "./release.ts";

const usage = "Usage: pnpm preview <pr> <issue> [--dry-run]";

async function main() {
  const args = process.argv.slice(2);
  const pack = args[0] === "package";
  const dry = args.at(-1) === "--dry-run";
  if (dry) args.pop();
  if (pack) args.shift();
  if (args.length !== (pack ? 3 : 2) || !args.every((arg) => /^[1-9]\d*$/.test(arg))) {
    throw new Error(usage);
  }
  const manifest = await readFile("Cargo.toml", "utf8");
  const sha = run("git", ["rev-parse", "HEAD"]).trim();
  if (pack) {
    if (dry || process.env["GITHUB_ACTIONS"] !== "true" || sha !== process.env["SHA"]) {
      throw new Error("Packaging requires the checked preview revision in CI.");
    }
    const version = `${formatVersion(manifestVersion(manifest))}-preview.${args.join(".")}`;
    await writeFile("Cargo.toml", withVersion(manifest, version));
    run("cargo", ["update", "--workspace", "--offline", "--quiet"]);
    run("scripts/package-app", [], true);
    const plist = "target/preview/Mira.app/Contents/Info.plist";
    await mkdir("target/preview");
    await copyFile(`target/releases/${version}/Mira.zip`, "target/preview/Mira.zip");
    run("ditto", ["-x", "-k", "target/preview/Mira.zip", "target/preview"]);
    run("codesign", ["--verify", "--deep", "--strict", "target/preview/Mira.app"]);
    const info = (key: string) => run("plutil", ["-extract", key, "raw", "-o", "-", plist]).trim();
    if (
      info("CFBundleIdentifier") !== "com.mira.app.preview" ||
      info("MiraReleaseVersion") !== version
    ) {
      throw new Error("The package isn't the requested preview.");
    }
    return;
  }

  const { owner, name } = manifestRepository(manifest);
  const [pr, issue] = args;
  const command = [
    "workflow",
    "run",
    "preview.yml",
    "--repo",
    `${owner}/${name}`,
    "-f",
    `pr=${pr}`,
    "-f",
    `issue=${issue}`,
    "-f",
    `sha=${sha}`,
  ];
  if (dry) console.log("gh", ...command);
  else run("gh", command, true);
}

try {
  await main();
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
}
