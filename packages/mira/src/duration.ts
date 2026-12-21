import * as Durations from "effect/Duration";
import * as Option from "effect/Option";

import type { Duration } from "./mira.ts";

export const millis = (
  field: "skillInterval" | "pauseAfter" | "timeout",
  duration: Duration | undefined,
): number | undefined => {
  if (duration === undefined) return undefined;
  let ms = NaN;
  if (typeof duration === "number") {
    ms = duration;
  } else if (typeof duration === "string" && Number.parseFloat(duration) >= 0) {
    const parsed = Durations.fromInput(duration);
    if (Option.isSome(parsed)) ms = Durations.toMillis(parsed.value);
  }
  if (!Number.isFinite(ms) || ms < 0)
    throw new RangeError(`${field} must be a finite non-negative duration`);
  return Math.min(Math.ceil(ms), Number.MAX_SAFE_INTEGER);
};
