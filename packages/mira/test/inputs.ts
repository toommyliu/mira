import { Script, type Inputs } from "../src/mira.ts";

export const inputs = {
  name: { type: "string", label: "Name" },
  kills: { type: "number", label: "Kills", default: 5 },
  loot: { type: "boolean", label: "Pick up drops" },
  mode: { type: "select", label: "Mode", options: ["Farm", "Quest"] },
  buy: { type: "select", label: "Buy", options: ["A", "B"], multiple: true },
  maps: { type: "string", label: "Maps", multiple: true, default: ["battleon"] },
} as const satisfies Inputs;

export const textDefault = {
  // @ts-expect-error a list of text has a list default
  maps: { type: "string", label: "Maps", multiple: true, default: "battleon" },
} as const satisfies Inputs;

// @ts-expect-error a type that isn't one of the four
export const unknownType = { x: { type: "integer", label: "X" } } as const satisfies Inputs;

export const read = () => {
  const values = Script.inputs(inputs);
  const name: string = values.name;
  const kills: number = values.kills;
  const loot: boolean = values.loot;
  const modes: "Farm" | "Quest" = values.mode;
  const bought: readonly ("A" | "B")[] = values.buy;
  const maps: readonly string[] = values.maps;
  // @ts-expect-error a list of text is a list
  const map: string = values.maps;
  // @ts-expect-error not an input
  const missing = values.missing;
  // @ts-expect-error not one of the options
  const merge: "Merge" = values.mode;
  // @ts-expect-error a multiple select is a list
  const one: string = values.buy;
  // @ts-expect-error values are read-only
  values.kills = 1;
  // @ts-expect-error the argument must be an input definition
  Script.inputs(unknownType);
  const typed: typeof values = Script.inputs<typeof inputs>();
  const plain: string | number | boolean | readonly string[] | undefined =
    Script.inputs()["anything"];
  return [name, kills, loot, modes, bought, maps, map, missing, merge, one, typed, plain];
};
