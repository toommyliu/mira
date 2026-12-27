import assert from "node:assert/strict";
import { test } from "node:test";

import { start } from "../packages/mira/src/bootstrap.ts";
import { Shops } from "../packages/mira/src/mira.ts";
import { connect, takePending } from "../packages/mira/src/native.ts";

test("shop rows select a listing to buy and an inventory item to sell", async () => {
  const requests: unknown[] = [];
  const item = { shopItemId: 9740, itemId: 11482, name: "Gem", quantity: 5 };
  connect({
    beginExit: () => assert.fail(),
    beginLogout: () => assert.fail(),
    call(id, request) {
      requests.push(JSON.parse(request));
      queueMicrotask(() => takePending(id)?.({ ok: true }));
    },
    cancel: () => assert.fail(),
    ask: () => assert.fail(),
    dismiss: () => assert.fail(),
    status: () => assert.fail(),
  });

  function* script() {
    yield* Shops.getItem(item);
    yield* Shops.canBuy(item);
    yield* Shops.getMaxBuyQuantity(item);
    yield* Shops.buy(item);
    yield* Shops.buy(item, { quantity: 2 });
    yield* Shops.sell(item, { quantity: 1 });
    yield* Shops.enhanceItem(item, { enhancement: "lucky" });
  }

  assert.equal(await new Promise<string>((resolve) => start(script, resolve)), "completed");
  const query = { shopItemId: 9740 };
  assert.deepEqual(requests, [
    { domain: "shops", op: "item", query },
    { domain: "shops", op: "canBuy", query },
    { domain: "shops", op: "maxBuyQuantity", query },
    { domain: "shops", op: "buy", query },
    { domain: "shops", op: "buy", query, quantity: 2 },
    { domain: "shops", op: "sell", query: { itemId: 11482 }, quantity: 1 },
    { domain: "shops", op: "enhanceItem", query: { itemId: 11482 }, enhancement: "lucky" },
  ]);
});
