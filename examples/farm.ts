import { Combat, Player, Script, type Inputs, type Meta } from "mira";

export const meta = {
  name: "Farm",
  description: "Kills a monster across the map until you hold enough of an item it drops.",
} satisfies Meta;

export const inputs = {
  monster: {
    type: "string",
    label: "Monster",
    description: "Name as it appears in game.",
    required: true,
    default: "Skeleton Warrior",
  },
  item: {
    type: "string",
    label: "Item",
    description: "Name as it appears in game.",
    required: true,
    default: "Bone Dust",
  },
  quantity: { type: "number", label: "Quantity", integer: true, min: 1, default: 5 },
} as const satisfies Inputs;

export default function* () {
  const { monster, item, quantity } = Script.inputs<typeof inputs>();
  if (!(yield* Player.isReady())) {
    console.log(`Log in and join a map with ${monster}, like /battleunderb, first.`);
    return;
  }

  if (yield* Combat.farm(monster, { name: item, quantity })) {
    console.log(`holding ${quantity} ${item}`);
  }
}
