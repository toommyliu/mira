import type { Condition } from "../src/mira.ts";

export const conditions: readonly Condition[] = [
  { type: "hp", of: "me", atMost: "0%" },
  { type: "mp", atLeast: "9%" },
  { type: "hp", of: "anyAlly", atMost: "33%" },
  { type: "mp", atLeast: "100%" },
  { type: "hp", of: "me", atMost: 6000 },
  { type: "aura", on: "target", name: "Burn", atLeast: 2.5 },
  // @ts-expect-error percentages must be whole
  { type: "hp", of: "me", atMost: "33.3%" },
  // @ts-expect-error percentages cannot be negative
  { type: "mp", atLeast: "-1%" },
  // @ts-expect-error percentages cannot exceed 100
  { type: "hp", of: "anyAlly", atLeast: "101%" },
];
