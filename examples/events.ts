import { Combat, Events, Packets, Player, Script, Wait } from "mira";

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and stand in a cell with monsters first.");
    return;
  }

  yield* Events.on({ type: "afk" }, function* ({ username, afk }) {
    console.log(`${username} afk ${afk}`);
  });
  yield* Events.on({ type: "afk", self: true, afk: true }, function* () {
    yield* Script.sleep("5 seconds");
    yield* Packets.sendToServer("%xt%zm%afk%1%false%");
  });
  yield* Events.on({ type: "itemDrop" }, function* (drop) {
    console.log(`dropped ${drop.quantity} ${drop.name}`);
  });
  yield* Events.on({ type: "zone" }, function* ({ zone }) {
    console.log(`zone ${zone === "" ? "default" : zone}`);
  });
  yield* Events.on({ type: "playerState", self: true, state: "dead" }, function* () {
    console.log("you died");
  });
  yield* Events.on({ type: "itemAdded", temp: true }, function* (item) {
    console.log(`got ${item.quantity} ${item.name}`);
  });
  yield* Events.on({ type: "questCompleted" }, function* ({ questId, name }) {
    console.log(`completed ${name} (${questId})`);
  });
  yield* Events.on({ type: "auraAdded", self: true }, function* ({ name, duration }) {
    console.log(`aura ${name} for ${duration ?? "?"}s`);
  });
  yield* Events.on({ type: "counterAttackStart" }, ({ monMapId }) =>
    Script.status(`Monster ${monMapId} started countering`),
  );
  yield* Events.on({ type: "counterAttackStop" }, ({ monMapId }) =>
    Script.status(`Monster ${monMapId} stopped countering`),
  );

  let remaining = 3;
  const messages = yield* Events.on({ type: "message" }, function* ({ text }, listener) {
    console.log(`says: ${text}`);
    if (--remaining === 0) yield* listener.stop();
  });
  const death = yield* Wait.forEvent(
    { type: "monsterDeath" },
    { trigger: () => Combat.attack("*"), timeout: "60 seconds" },
  );
  yield* messages.stop();
  console.log(death === null ? "nothing died in time" : `monster ${death.monMapId} died`);

  while (!Script.signal.aborted) {
    yield* Script.sleep("1 second");
  }
}
