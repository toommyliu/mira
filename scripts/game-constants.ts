import { readFileSync } from "node:fs";

function constants(path: string, pattern: RegExp) {
  const source = readFileSync(new URL(path, import.meta.url), "utf8");
  const rows = Array.from(source.matchAll(pattern), ([, name, value]) => [name!, value!] as const);
  if (!rows.length) throw new Error(`No constants found in ${path}`);
  return rows;
}

export const equipmentSlots = () =>
  constants("../crates/protocol/src/equipment.rs", /pub const (\w+): Self = Self\(("[^"]+")\);/g);

export const gamePaths = () =>
  constants("../src/bridge/paths.rs", /pub\(crate\) const (\w+): &str = ("[^"]+");/g);
