import { Packets, Player, Script, Wait } from "mira";

export default function* () {
  if (!(yield* Player.isReady())) {
    console.log("Log in and enter a map first.");
    return;
  }

  const outgoing = yield* Packets.on({ from: "client" }, function* (packet) {
    console.log(`sent ${packet.cmd} ${packet.args.join(", ")}`);
  });

  const arrival = yield* Wait.forPacket(
    { from: "server", cmd: "moveToArea" },
    { trigger: () => Player.joinMap("yulgar"), timeout: "10 seconds" },
  );
  yield* outgoing.stop();
  console.log(`moveToArea arrived: ${arrival !== null}`);

  console.log(`sent afk: ${yield* Packets.sendToServer("%xt%zm%afk%1%false%")}`);
  yield* Script.sleep("5 seconds");
  console.log(`sent afk: ${yield* Packets.sendToServer("%xt%zm%afk%1%true%")}`);
}
