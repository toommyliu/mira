import { Bank, Inventory, Player } from "mira";

const DEPOSIT = "beetle general pet";
const SWAP_FOR = "crag & bamboozle";

function* where(name: string) {
  const banked = yield* Bank.contains(name);
  const bagged = yield* Inventory.contains(name);
  return `${name}: ${banked ? "bank" : bagged ? "bag" : "missing"}`;
}

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and stand somewhere out of combat first.");
    return;
  }

  if (!(yield* Bank.open())) {
    console.log("The bank didn't open.");
    return;
  }

  console.log(
    `bank: ${yield* Bank.getUsedSlots()} of ${yield* Bank.getSlots()} used, ${yield* Bank.getAvailableSlots()} free`,
  );
  for (const item of yield* Bank.getItems()) {
    console.log(`${item.name} x${item.quantity}/${item.maxStack} [${item.pool}]`);
  }

  console.log(`isOpen: ${yield* Bank.isOpen()}`);

  console.log(`before: ${yield* where(DEPOSIT)}, ${yield* where(SWAP_FOR)}`);
  console.log(`swap ${DEPOSIT} for ${SWAP_FOR}: ${yield* Bank.swap(DEPOSIT, SWAP_FOR)}`);
  console.log(`after: ${yield* where(DEPOSIT)}, ${yield* where(SWAP_FOR)}`);
}
