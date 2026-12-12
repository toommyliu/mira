import {
  Auth,
  Combat,
  Player,
  Script,
  Session,
  Settings,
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
      "Turn on infinite range, skip cutscenes, anti-counter, anti-AFK, auto zone and minimal rendering for this run.",
    default: true,
  },
} as const satisfies Inputs;

export default function* () {
  const { leader, fight, profile, settings } = Script.inputs<typeof inputs>();
  if (settings) {
    yield* Settings.update(
      {
        infiniteRange: true,
        skipCutscenes: true,
        antiCounter: true,
        antiAfk: true,
        autoZone: true,
        rendering: "minimal",
      },
      { temporary: true },
    );
  }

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
