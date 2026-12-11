import {
  Bank,
  Drops,
  House,
  Inventory,
  Items,
  TempInventory,
  type ItemCount,
} from "../src/mira.ts";

const requirement: ItemCount = { itemId: 3, name: "Gem", quantity: 50 };

export const calls = [
  Items.contains(requirement),
  Items.contains({ name: "Gem", quantity: 50 }),
  Items.ensure(requirement, 1),
  Items.ensure({ itemId: 3, quantity: 50 }),
  Inventory.contains({ name: "Gem" }),
  TempInventory.contains({ name: "Scale", quantity: 10 }),
  Bank.contains({ itemId: 3, quantity: 50 }),
  House.contains({ name: "Chair", quantity: 2 }),
  Drops.contains({ name: "Gem", quantity: 2 }),
  // @ts-expect-error getQuantity takes only an item selector
  Inventory.getQuantity({ itemId: 3, quantity: 50 }),
];
