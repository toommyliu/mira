import {
  Auth,
  Combat,
  Player,
  Script,
  Session,
  Settings,
  type GameSettings,
  type Inputs,
  type KillOptions,
  type Meta,
} from "mira";

export const meta = {
  name: "Follower",
  description:
    "Follows another player to their room and cell, with settings for fighting beside them.",
} satisfies Meta;

export const inputs = {
  leader: {
    type: "string",
    label: "Leader",
    description: "Another tab, or a player on your server.",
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

export default function* () {
  const { settings } = Script.inputs<typeof inputs>();
  if (!settings) {
    yield* followLeader();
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
    yield* followLeader();
  } finally {
    yield* Settings.update(before);
  }
}

function* followLeader() {
  const { leader, fight, profile } = Script.inputs<typeof inputs>();
  yield* Player.follow(leader);
  if (!fight) {
    yield* Script.sleep(Infinity);
    return;
  }
  const killing: KillOptions = profile.trim() === "" ? {} : { profile: profile.trim() };
  const myTab = yield* Session.subscribe((yield* Auth.getUsername()) ?? "");
  while (true) {
    if (!(yield* Combat.kill("*", killing))) yield* myTab.take();
  }
}
