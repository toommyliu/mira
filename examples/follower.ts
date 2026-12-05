import { Effect } from "effect";
import {
  Auth,
  Combat,
  Player,
  Script,
  Session,
  Settings,
  World,
  type GameSettings,
  type Inputs,
  type KillOptions,
  type Meta,
  type SessionPlace,
} from "mira";

export const meta = {
  name: "Follower",
  description:
    "Follows a character open in another tab to its server, room and cell, with settings for fighting beside it.",
} satisfies Meta;

export const inputs = {
  leader: {
    type: "string",
    label: "Leader",
    description: "The character to follow. It must be logged in on another tab.",
    required: true,
  },
  fight: {
    type: "boolean",
    label: "Fight",
    description: "Attack monsters in the leader's cell.",
    default: true,
  },
  profile: {
    type: "string",
    label: "Combat profile",
    description: "Leave empty to use skills 1 to 4.",
  },
  settings: {
    type: "boolean",
    label: "Follower settings",
    description:
      "Turn on infinite range, skip cutscenes, anti-counter, anti-AFK, auto zone and minimal rendering while following, and put them back when the script stops.",
    default: true,
  },
} as const satisfies Inputs;

const touched = ({
  infiniteRange,
  skipCutscenes,
  antiCounter,
  antiAfk,
  autoZone,
  rendering,
}: GameSettings) => ({ infiniteRange, skipCutscenes, antiCounter, antiAfk, autoZone, rendering });

const same = (name: string | null, other: string) => name?.toLowerCase() === other.toLowerCase();

const area = ({ map, room, house }: SessionPlace) =>
  house !== null ? `${house}'s house` : room === null ? map : `${map}-${room}`;

function* reachServer(server: string) {
  if (same(yield* Auth.getServer(), server)) return true;
  console.log(`Switching to ${server}.`);
  yield* Auth.logout();
  if (!(yield* Auth.login())) return false;
  const connected = yield* Auth.connect(server);
  if (!connected.ok) console.log(`Couldn't join ${server}: ${connected.message}`);
  return connected.ok;
}

function* standingAt(place: SessionPlace) {
  return (
    same(yield* Player.getMap(), place.map) &&
    (place.room === null || (yield* World.getRoomNumber()) === place.room) &&
    same(yield* Player.getCell(), place.cell)
  );
}

function* follow(name: string, place: SessionPlace) {
  if (!(yield* reachServer(place.server))) return false;
  if (yield* standingAt(place)) return true;
  return yield* Player.goToPlayer(name);
}

export default function* () {
  const { leader: name, settings } = Script.inputs<typeof inputs>();
  if (!(yield* Player.isReady())) {
    console.log("Log in first.");
    return;
  }
  const self = (yield* Session.getAll()).find((tab) => tab.self);
  if (self === undefined) {
    console.log("This tab is still loading your character. Start the script again in a moment.");
    return;
  }
  if (same(self.username, name)) {
    console.log("That's this tab's character. Pick the character in another tab.");
    return;
  }

  if (!settings) {
    yield* followLeader(name, self.username);
    return;
  }
  const before = touched(yield* Settings.get());
  try {
    yield* Settings.update({
      infiniteRange: true,
      skipCutscenes: true,
      antiCounter: true,
      antiAfk: true,
      autoZone: true,
      rendering: "minimal",
    });
    yield* followLeader(name, self.username);
  } finally {
    yield* Settings.update(before);
  }
}

function* followLeader(name: string, me: string) {
  const { fight, profile } = Script.inputs<typeof inputs>();

  const leader = yield* Session.subscribe(name);
  const mine = yield* Session.subscribe(me);
  yield* leader.take();
  yield* mine.take();
  const changed = () => Effect.raceFirst(leader.take(), mine.take());

  const killing: KillOptions = profile.trim() === "" ? {} : { profile: profile.trim() };
  let said = "";
  const say = (message: string) => {
    if (message !== said) console.log(message);
    said = message;
  };
  let blocked: string | null = null;

  while (true) {
    const status = yield* Session.get(name);
    const place = status?.place ?? null;
    if (place === null) {
      blocked = null;
      say(
        status === null
          ? `Waiting for a tab to log in as ${name}.`
          : `Waiting for ${name} to join a map.`,
      );
      yield* changed();
      continue;
    }
    const key = JSON.stringify(place);
    if (key === blocked) {
      yield* changed();
      continue;
    }
    if (!(yield* follow(name, place))) {
      blocked = key;
      say(`Couldn't reach ${name} in ${area(place)}. Waiting for them to move.`);
      yield* changed();
      continue;
    }
    blocked = null;
    yield* World.setSpawnPoint();
    say(`Following ${name} in ${area(place)}, ${place.cell}.`);
    if (!fight) {
      yield* changed();
      continue;
    }
    const busy = yield* Effect.raceFirst(Effect.as(changed(), true), Combat.kill("*", killing));
    if (!busy) yield* changed();
  }
}
