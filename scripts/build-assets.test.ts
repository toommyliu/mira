import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  mkdirSync,
  mkdtempDisposableSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";

import { assets, outputManifest } from "./build-assets.ts";

function copyProject(cwd: string) {
  cpSync("scripts/asset-inputs", join(cwd, "scripts/asset-inputs"), { recursive: true });
  for (const name of ["shared", "runtime", "web"]) {
    for (const file of readFileSync(`scripts/asset-inputs/${name}`, "utf8").trim().split("\n")) {
      cpSync(file, join(cwd, file), { recursive: true });
    }
  }
}

test("only the affected asset key changes unless a shared input changes", () => {
  using project = mkdtempDisposableSync(join(tmpdir(), "mira-inputs-"));
  const cwd = project.path;
  copyProject(cwd);
  const keys = () =>
    Object.fromEntries(
      execFileSync(process.execPath, ["scripts/build-assets.ts", "keys"], { cwd, encoding: "utf8" })
        .trim()
        .split("\n")
        .map((row) => row.split("=")),
    );
  const original = keys();
  appendFileSync(join(cwd, "packages/web/src/styles.css"), "\n");
  const web = keys();
  assert.equal(web.runtime, original.runtime);
  assert.notEqual(web.web, original.web);
  appendFileSync(join(cwd, "packages/docs/src/styles/theme.css"), "\n");
  const theme = keys();
  assert.equal(theme.runtime, web.runtime);
  assert.notEqual(theme.web, web.web);
  appendFileSync(join(cwd, "packages/mira/src/mira.ts"), "\n");
  const sdk = keys();
  assert.equal(sdk.web, theme.web);
  assert.notEqual(sdk.runtime, theme.runtime);
  appendFileSync(join(cwd, "pnpm-lock.yaml"), "\n");
  const shared = keys();
  assert.notEqual(shared.runtime, sdk.runtime);
  assert.notEqual(shared.web, sdk.web);
});

test("cache hits require every table and embedded file to match the inputs", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "mira-outputs-"));
  for (const asset of assets) {
    const outputs = Object.values(asset.outputs).map((file) =>
      file.endsWith(".rs") ? file : join(file, "nested", "asset"),
    );
    const manifest = outputManifest(asset, dir.path, "key");
    for (const file of outputs) {
      const path = join(dir.path, file);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, file);
    }
    assert.equal(manifest.valid(), false);
    manifest.save();
    assert.equal(manifest.valid(), true);
    assert.equal(outputManifest(asset, dir.path, "other").valid(), false);
    for (const file of outputs) {
      const path = join(dir.path, file);
      rmSync(path);
      assert.equal(manifest.valid(), false, file);
      writeFileSync(path, "truncated");
      assert.equal(manifest.valid(), false, file);
      writeFileSync(path, file);
      assert.equal(manifest.valid(), true, file);
    }
  }
});

test("Cargo repairs damaged assets and leaves untouched warm builds fresh", () => {
  using project = mkdtempDisposableSync(join(tmpdir(), "mira-cargo-"));
  const cwd = project.path;
  copyProject(cwd);
  for (const dir of ["node_modules", ...assets.map((asset) => asset.dependencies)]) {
    symlinkSync(resolve(dir), join(cwd, dir));
  }
  writeFileSync(
    join(cwd, "Cargo.toml"),
    `[package]
name = "mira-assets-test"
version = "0.0.0"
edition = "2024"
[lib]
path = "lib.rs"
`,
  );
  writeFileSync(
    join(cwd, "lib.rs"),
    'pub const WEB: &str = include_str!(concat!(env!("OUT_DIR"), "/web_assets.rs"));',
  );
  const cache = join(cwd, "cache");
  const check = () => {
    const result = execFileSync(
      "cargo",
      ["check", "--quiet", "--offline", "--message-format=json"],
      {
        cwd,
        env: { ...process.env, CARGO_TARGET_DIR: join(cwd, "target"), MIRA_ASSET_CACHE: cache },
        encoding: "utf8",
      },
    );
    let fresh = true;
    for (const line of result.trim().split("\n")) {
      const message: unknown = JSON.parse(line);
      assert.ok(message && typeof message === "object");
      if ("fresh" in message && !message.fresh) fresh = false;
    }
    return fresh;
  };

  check();
  assert.equal(check(), true);
  for (const [file, damage] of [
    [join(cache, "runtime", "types/node_modules/mira/mira.d.ts"), rmSync],
    [join(cache, "web", "web/index.html"), (path: string) => writeFileSync(path, "")],
  ] as const) {
    const original = readFileSync(file);
    damage(file);
    assert.equal(check(), false);
    assert.deepEqual(readFileSync(file), original);
    assert.equal(check(), true);
  }
});

test("the build script never watches its own output directory", () => {
  using dir = mkdtempDisposableSync(join(tmpdir(), "mira-watched-"));
  const { MIRA_ASSET_CACHE: _, ...env } = process.env;
  const output = execFileSync(process.execPath, ["scripts/build-assets.ts", "build"], {
    env: { ...env, OUT_DIR: dir.path },
    encoding: "utf8",
  });
  const watched = output.match(/(?<=^cargo::rerun-if-changed=).+/gm) ?? [];
  assert.deepEqual(
    watched.filter((path) => path.startsWith(dir.path)),
    [],
  );
});
