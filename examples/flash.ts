import { Flash, Player } from "mira";

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and enter a map first.");
    return;
  }

  const map = yield* Flash.get<string>("world.strMapName");
  const cell = yield* Flash.get<string>("world.strFrame");
  const gold = yield* Flash.get<number>("world.myAvatar.objData.intGold");
  const server = yield* Flash.get<string>("objServerInfo.sName");
  const username = yield* Flash.getStatic<string>("loginInfo.strUsername");
  console.log(`${username} in ${map} ${cell} on ${server}, ${gold} gold`);

  const monsters = yield* Flash.get<number>("world.monsters.length");
  if (monsters !== null && monsters > 0) {
    console.log(
      `first monster: ${yield* Flash.get<string>("world.monsters.0.objData.strMonName")}`,
    );
  }
  console.log(`avatar drawn: ${!(yield* Flash.isNull("world.myAvatar.pMC"))}`);

  yield* Flash.set("world.WALKSPEED", 16);
  yield* Flash.call("world.moveToCell", "Enter", "Spawn");
}
