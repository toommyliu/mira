import type { Effect } from "effect/Effect";

import { Army, Events, Packets, Player, Session, Wait, type Work } from "../src/mira.ts";

export function* watch(): Work<void> {
  yield* Events.on({ type: "afk" }, function* () {
    const messages = yield* Events.subscribe({ type: "message" });
    yield* messages.close();
  });
  yield* Session.on("Leader", () => Packets.subscribe());
  function* received() {
    const packets = yield* Packets.subscribe();
    try {
      return (yield* packets.take()).from === "server";
    } finally {
      yield* packets.close();
    }
  }
  yield* Wait.until(received);
  yield* Army.until("ready", { done: Player.isReady, work: received });
  yield* Army.takeTurns("rest", {
    players: [1, 2],
    turn: function* () {
      yield* Player.rest();
    },
  });
}

export const ready: Effect<boolean> = Wait.until(Player.isReady);
export const sync: Effect<void> = Army.until("ready", { done: Player.isReady, work: Player.rest });

// @ts-expect-error a wait condition must return a boolean
export const invalid = Wait.until(() => Events.subscribe({ type: "afk" }));
