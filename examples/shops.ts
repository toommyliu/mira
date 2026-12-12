import { Inventory, Player, Shops, type ShopItem } from "mira";

const MAP = "arcangrove";
const SHOP_ID = 211;

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and stand somewhere out of combat first.");
    return;
  }

  if (!(yield* Player.joinMap(MAP))) {
    console.log(`Couldn't join ${MAP}.`);
    return;
  }

  if (!(yield* Shops.load(SHOP_ID))) {
    console.log(`Shop ${SHOP_ID} didn't open.`);
    return;
  }

  const shop = yield* Shops.getCurrent();
  if (shop === null) return;
  console.log(`${shop.name} (${shop.id}), merge: ${shop.merge}, limited: ${shop.limited}`);
  let pick: ShopItem | null = null;
  for (const item of shop.items) {
    const needs = item.requirements.map((need) => `${need.name} x${need.quantity}`).join(", ");
    const buyable = yield* Shops.canBuy(item);
    console.log(
      `[${item.shopItemId}] ${item.name} x${item.quantity}: ${item.cost} ${item.coins ? "AC" : "gold"}${needs ? `, needs ${needs}` : ""}, canBuy ${buyable}`,
    );
    if (buyable && !item.coins && pick === null) {
      pick = item;
    }
  }

  if (pick === null) {
    console.log("Nothing here is buyable with gold.");
    return;
  }

  const inventoryItem = { itemId: pick.itemId };
  console.log(`${pick.name}: max ${yield* Shops.getMaxBuyQuantity(pick)}`);
  console.log(`before: ${yield* Inventory.getQuantity(inventoryItem)}`);
  const bought = yield* Shops.buy(pick);
  console.log(`buy: ${bought}`);
  console.log(`after buying: ${yield* Inventory.getQuantity(inventoryItem)}`);
  if (bought) {
    console.log(`sell one: ${yield* Shops.sell(pick, { quantity: 1 })}`);
    console.log(`after selling: ${yield* Inventory.getQuantity(inventoryItem)}`);
  }
  console.log(`close: ${yield* Shops.close()}, isOpen: ${yield* Shops.isOpen()}`);
}
