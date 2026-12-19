import type { EnhancementSlot, InventoryPool, ItemQuery } from "./mira.ts";

export type WireArgs = {
  inventory:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
    | [op: "equipped", args: { query: ItemQuery }]
    | [op: "slots"]
    | [op: "usedSlots", args?: { pool?: InventoryPool | null | undefined }]
    | [op: "availableSlots", args?: { pool?: InventoryPool | null | undefined }]
    | [op: "equip", args: { query: ItemQuery; wear?: boolean | null | undefined }]
    | [
        op: "equipByEnhancement",
        args: {
          enhancement: string;
          special?: string | null | undefined;
          slot?: EnhancementSlot | null | undefined;
          wear?: boolean | null | undefined;
        },
      ]
    | [op: "unequip", args: { query: ItemQuery }]
    | [op: "wear", args: { query: ItemQuery }]
    | [op: "use", args: { query: ItemQuery }];
  tempInventory:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }];
  bank:
    | [op: "load"]
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
    | [op: "slots"]
    | [op: "usedSlots"]
    | [op: "availableSlots"]
    | [op: "isOpen"]
    | [op: "open"]
    | [op: "deposit", args: { query: ItemQuery }]
    | [op: "withdraw", args: { query: ItemQuery }]
    | [op: "swap", args: { inventoryQuery: ItemQuery; bankQuery: ItemQuery }];
  house:
    | [op: "items"]
    | [op: "item", args: { query: ItemQuery }]
    | [op: "quantity", args: { query: ItemQuery }]
    | [op: "contains", args: { query: ItemQuery; quantity?: number | null | undefined }]
    | [op: "slots"]
    | [op: "usedSlots"]
    | [op: "availableSlots"];
};
