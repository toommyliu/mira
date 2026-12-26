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
    { id: 1, name: "@demo/community-scripts", kind: "package" },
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
    entry("reputation", "Farm every faction reputation to rank 10", {
      source: 1,
      folder: "Farming/Reputation/Chaos saga and Lore/Every faction to rank 10",
    }),
    entry("bank", "Tidy the bank"),
    entry("hunt-community", "Hunt Ultra", { source: 1, folder: "Bosses" }),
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

type Form = typeof ScriptInputs.Encoded;

const room: Form["fields"][number] = {
  ...field,
  key: "room",
  label: "Room",
  kind: "select",
  options: ["Public", "Private"],
  default: "Private",
};

const FIELDS: Readonly<Record<string, Form["fields"]>> = {
  hunt: [
    { ...field, key: "boss", label: "Boss", kind: "text", required: true, default: "" },
    {
      ...field,
      key: "kills",
      label: "Kills",
      description: "Stops after this many.",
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
    room,
  ],
  gold: [
    {
      ...field,
      key: "gold",
      label: "Gold",
      description: "Stops at this much.",
      kind: "number",
      integer: true,
      min: 1,
      max: 100_000_000,
      default: 5_000_000,
    },
    room,
  ],
  legion: [
    {
      ...field,
      key: "tokens",
      label: "Tokens",
      kind: "number",
      integer: true,
      min: 1,
      max: null,
      default: null,
    },
  ],
  "skua-void": [
    {
      ...field,
      key: "SoloingClass",
      label: "Soloing class",
      kind: "text",
      required: false,
      default: "Void Highlord",
    },
    { ...field, key: "PrivateRooms", label: "Private rooms", kind: "boolean", default: true },
  ],
};

const PRESET_VALUES: Readonly<Record<string, Form["current"]>> = {
  engineer: { boss: "Ultra Engineer", kills: 10, rarity: ["Rare", "Legendary"] },
  ezrajal: { boss: "Ultra Ezrajal", kills: 1, room: "Public" },
  solo: { SoloingClass: "Legion Revenant" },
};

export function inputs(id: string): typeof ScriptInputs.Encoded | null {
  const found = library.entries.find((each) => each.id === id);
  if (found === undefined) return null;
  return {
    unread: id === "skua-story",
    presets: found.presets.map((preset) => ({ ...preset, values: PRESET_VALUES[preset.id] ?? {} })),
    current: id === "hunt" ? { boss: "Ultra Engineer", kills: 3 } : {},
    defaults: {},
    fields: FIELDS[id] ?? [],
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
