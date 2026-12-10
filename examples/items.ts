import { Items, Player } from "mira";

const ITEM = "gear of doom";
const QUANTITY = 3;

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and stand somewhere out of combat first.");
    return;
  }

  console.log(`own ${QUANTITY} ${ITEM} anywhere: ${yield* Items.contains(ITEM, QUANTITY)}`);
  console.log(`hold ${QUANTITY} ${ITEM} outside the bank: ${yield* Items.ensure(ITEM, QUANTITY)}`);
}
