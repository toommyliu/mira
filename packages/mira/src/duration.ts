import * as Durations from "effect/Duration";
import * as Option from "effect/Option";

import type { Duration } from "./mira.ts";

const parse = (duration: Duration): number => {
  if (typeof duration === "number") return duration;
  if (typeof duration !== "string") return NaN;
  const parsed = Durations.fromInput(duration);
  if (Option.isNone(parsed)) return NaN;
  const amount = Number.parseFloat(duration);
  return amount < 0 ? amount : Durations.toMillis(parsed.value);
};

export const millis = (
  field: "skillInterval" | "pauseAfter" | "timeout",
  duration: Duration | undefined,
): number | undefined => {
  if (duration === undefined) return undefined;
  const ms = parse(duration);
  if (!Number.isFinite(ms) || ms < 0)
    throw new RangeError(`${field} must be a finite non-negative duration`);
  return Math.min(Math.ceil(ms), Number.MAX_SAFE_INTEGER);
};

export const waitMillis = (
  field: "duration" | "interval" | "timeout",
  duration: Duration,
): number => {
  const ms = parse(duration);
  if (Number.isNaN(ms))
    throw new RangeError(`${field} must be in milliseconds or a string such as "2 minutes"`);
  return Math.max(0, ms);
};
