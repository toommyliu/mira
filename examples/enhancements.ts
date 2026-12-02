import { Inventory, Player, type EnhancementSelector, type EnhancementSlot, type Item } from "mira";

type Known = {
  readonly slot: EnhancementSlot;
  readonly label: string;
  readonly selector: EnhancementSelector | null;
  readonly patternId: number;
  readonly procId: number;
};

const SLOTS: Readonly<Record<string, EnhancementSlot>> = {
  Weapon: "weapon",
  ar: "class",
  he: "helm",
  ba: "cape",
};

const ALL_SLOTS = ["weapon", "class", "helm", "cape"] as const;

const BASICS = [
  ["fighter", 2, true],
  ["thief", 3, true],
  ["hybrid", 5, true],
  ["wizard", 6, true],
  ["healer", 7, true],
  ["spellbreaker", 8, false],
  ["lucky", 9, true],
] as const;

const AWE_TRAITS = [
  ["spiral carve", 2],
  ["awe blast", 3],
  ["health vamp", 4],
  ["mana vamp", 5],
  ["powerword die", 6],
] as const;

const FORGE_WEAPONS: readonly (readonly [EnhancementSelector, number, number])[] = [
  [{ enhancement: "forge" }, 10, 0],
  [{ enhancement: "forge", special: "lacerate" }, 10, 7],
  [{ enhancement: "forge", special: "smite" }, 10, 8],
  [{ enhancement: "forge", special: "valiance" }, 10, 9],
  [{ enhancement: "forge", special: "arcana's concerto" }, 10, 10],
  [{ enhancement: "depths", special: "acheron" }, 23, 11],
  [{ enhancement: "wizard", special: "elysium" }, 6, 12],
  [{ enhancement: "forge", special: "praxis" }, 10, 13],
  [{ enhancement: "fighter", special: "dauntless" }, 2, 14],
  [{ enhancement: "forge", special: "ravenous" }, 10, 15],
];

const FORGE_HELMS: readonly (readonly [EnhancementSelector, number])[] = [
  [{ enhancement: "forge" }, 10],
  [{ enhancement: "vim", special: "ether" }, 25],
  [{ enhancement: "examen", special: "ether" }, 26],
  [{ enhancement: "pneuma", special: "clairvoyance" }, 27],
  [{ enhancement: "anima", special: "clairvoyance" }, 28],
  [{ enhancement: "grimskull", special: "hearty" }, 32],
];

const FORGE_CAPES: readonly (readonly [EnhancementSelector, number])[] = [
  [{ enhancement: "forge" }, 10],
  [{ enhancement: "forge", special: "absolution" }, 11],
  [{ enhancement: "forge", special: "avarice" }, 12],
  [{ enhancement: "forge", special: "vainglory" }, 24],
  [{ enhancement: "forge", special: "penitence" }, 29],
  [{ enhancement: "forge", special: "lament" }, 30],
];

const UNSOLD = [
  ["Adventurer", 1],
  ["Armsman", 4],
] as const;

const describe = (selector: EnhancementSelector) =>
  selector.special === undefined
    ? `{ enhancement: "${selector.enhancement}" }`
    : `{ enhancement: "${selector.enhancement}", special: "${selector.special}" }`;

const sold = (
  slot: EnhancementSlot,
  selector: EnhancementSelector,
  patternId: number,
  procId = 0,
): Known => ({ slot, label: describe(selector), selector, patternId, procId });

const KNOWN: readonly Known[] = [
  ...ALL_SLOTS.flatMap((slot) =>
    BASICS.map(([enhancement, patternId]) => sold(slot, { enhancement }, patternId)),
  ),
  ...BASICS.flatMap((basic) =>
    basic[2]
      ? AWE_TRAITS.map(([special, procId]) =>
          sold("weapon", { enhancement: basic[0], special }, basic[1], procId),
        )
      : [],
  ),
  ...FORGE_WEAPONS.map(([selector, patternId, procId]) =>
    sold("weapon", selector, patternId, procId),
  ),
  ...FORGE_HELMS.map(([selector, patternId]) => sold("helm", selector, patternId)),
  ...FORGE_CAPES.map(([selector, patternId]) => sold("cape", selector, patternId)),
  ...ALL_SLOTS.flatMap((slot) =>
    UNSOLD.map(([name, patternId]) => ({
      slot,
      label: `${name} (no shop sells it)`,
      selector: null,
      patternId,
      procId: 0,
    })),
  ),
];

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in first.");
    return;
  }

  const matches = new Map<Known, Item[]>();
  const unknown: Item[] = [];
  let unenhanced = 0;
  for (const item of yield* Inventory.getItems()) {
    const slot = SLOTS[item.slot];
    if (slot === undefined) continue;
    const enhancement = item.enhancement;
    if (enhancement === null) {
      unenhanced++;
      continue;
    }
    const patternId = enhancement.patternId ?? 0;
    const procId = enhancement.procId ?? 0;
    const match = KNOWN.find(
      (entry) => entry.slot === slot && entry.patternId === patternId && entry.procId === procId,
    );
    if (match === undefined) unknown.push(item);
    else matches.set(match, [...(matches.get(match) ?? []), item]);
  }

  for (const slot of ALL_SLOTS) {
    console.log(`== ${slot} ==`);
    const missing: string[] = [];
    for (const entry of KNOWN.filter((entry) => entry.slot === slot)) {
      const items = [...(matches.get(entry) ?? [])].sort(
        (left, right) => (right.enhancement?.level ?? 0) - (left.enhancement?.level ?? 0),
      );
      if (items.length === 0) {
        if (entry.selector !== null) missing.push(entry.label);
        continue;
      }
      const list = items
        .map(
          (item, index) =>
            `${item.name} (lvl ${item.enhancement?.level ?? 0})${index === 0 && entry.selector !== null ? " *" : ""}`,
        )
        .join(", ");
      console.log(`${entry.label}: ${list}`);
    }
    if (missing.length > 0) console.log(`missing: ${missing.join(", ")}`);
  }

  for (const item of unknown) {
    console.log(
      `unrecognized: ${item.name} [${item.slot}] pattern ${item.enhancement?.patternId ?? 0}, proc ${item.enhancement?.procId ?? 0}, lvl ${item.enhancement?.level ?? 0}`,
    );
  }
  console.log(`${unenhanced} weapon, class, helm, or cape items have no enhancement.`);
  console.log("* is the item Inventory.equipByEnhancement picks for that selector with that slot.");
}
