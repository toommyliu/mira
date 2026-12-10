import { Script, type ScriptOptions, type ScriptOptionsPatch } from "../src/mira.ts";

export const accepted: readonly ScriptOptionsPatch[] = [
  { stalled: { action: "relogin" } },
  { stalled: { action: null } },
  { every: { minutes: 90 } },
  { safeStartStop: false, every: { action: "restart", minutes: 120 } },
];

export const rejected: readonly ScriptOptionsPatch[] = [
  // @ts-expect-error an action outside the list
  { stalled: { action: "reboot" } },
  // @ts-expect-error minutes are a number
  { every: { minutes: "90" } },
];

export const updated = Script.options.update({ stalled: { action: "relogin" } });

export const stored = (options: ScriptOptions) => {
  const action: "restart" | "relogin" | null = options.stalled.action;
  const minutes: number = options.every.minutes;
  return { action, minutes };
};
