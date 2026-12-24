import type { Library, ScriptInputs, Servers } from "../src/api.ts";

type Entry = (typeof Library.Encoded)["entries"][number];

const entry = (id: string, name: string, over: Partial<Entry> = {}): Entry => ({
  id,
  source: null,
  folder: null,
  name,
  description: null,
  tags: [],
  kind: "typescript",
  presets: [],
  ...over,
});

export const library: typeof Library.Encoded = {
  sources: [
    { id: 1, name: "Community scripts", kind: "package" },
    { id: 2, name: "Skua", kind: "skua" },
  ],
  recents: ["hunt", "gold"],
  entries: [
    entry("hunt", "Hunt Ultra", {
      folder: "Bosses",
      description: "Joins the room, waits for the party and fights until the drop lands.",
      tags: ["boss", "party"],
      presets: [
        { id: "engineer", name: "Ultra Engineer" },
        { id: "ezrajal", name: "Ultra Ezrajal" },
      ],
    }),
    entry("dailies", "Boss dailies", { folder: "Bosses", tags: ["daily"] }),
    entry("gold", "Farm gold", { folder: "Farming", tags: ["gold"] }),
    entry("reputation", "Farm every faction reputation to rank 10", { folder: "Farming" }),
    entry("bank", "Tidy the bank"),
    entry("nulgath", "Nulgath dailies", { source: 1, folder: "Nulgath", tags: ["daily"] }),
    entry("legion", "Legion tokens", { source: 1, folder: "Legion" }),
    entry("skua-void", "Void Highlord", {
      source: 2,
      folder: "Classes",
      kind: "skua",
      presets: [{ id: "solo", name: "Solo" }],
    }),
    entry("skua-story", "Complete all story", { source: 2, folder: "Story", kind: "skua" }),
  ],
};

const field = { group: null, description: null };

export function inputs(id: string): typeof ScriptInputs.Encoded | null {
  const found = library.entries.find((each) => each.id === id);
  if (found === undefined) return null;
  if (found.kind === "skua") return { kind: "skua", presets: found.presets };
  return {
    kind: "typescript",
    presets: found.presets,
    current: id === "hunt" ? { boss: "Ultra Engineer", kills: 3 } : {},
    defaults: {},
    fields: [
      { ...field, key: "boss", label: "Boss", kind: "text", required: true, default: "" },
      {
        ...field,
        key: "kills",
        label: "Kills",
        description: "Stops after this many. Leave empty to keep going.",
        kind: "number",
        integer: true,
        min: 1,
        max: 999,
        default: null,
      },
      {
        ...field,
        key: "items",
        label: "Items to keep",
        group: "Drops",
        kind: "multiText",
        required: false,
        default: ["Aura", "Insignia"],
      },
      {
        ...field,
        key: "rarity",
        label: "Rarity",
        group: "Drops",
        kind: "multiSelect",
        options: ["Common", "Rare", "Legendary"],
        default: ["Rare"],
      },
      {
        ...field,
        key: "bank",
        label: "Bank drops",
        group: "Drops",
        kind: "boolean",
        default: true,
      },
      {
        ...field,
        key: "room",
        label: "Room",
        kind: "select",
        options: ["Public", "Private"],
        default: "Private",
      },
    ],
  };
}

export const servers: typeof Servers.Encoded = {
  status: "done",
  ageMs: 4_000,
  ready: true,
  stale: false,
  servers: [
    server("Artix", 1840, 42),
    server("Galanoth", 2000, 45),
    server("Yorumi", 610, 118),
    server("Safiria", 320, 51, { members: true }),
    server("Yokai", 1210, 236),
    server("Twilly", 0, null, { online: false }),
  ],
};

function server(
  name: string,
  players: number,
  pingMs: number | null,
  over: { online?: boolean; members?: boolean } = {},
) {
  return { name, players, capacity: 2000, online: true, members: false, pingMs, ...over };
}
