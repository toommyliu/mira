import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Schedule from "effect/Schedule";

import { decodeLog, decodeSnapshot, type LogEvent, type Snapshot } from "./api.ts";

const SILENCE_MS = 45_000;

export class Unauthorized extends Data.TaggedError("Unauthorized") {}
export class Outdated extends Data.TaggedError("Outdated") {}
class Lost extends Data.TaggedError("Lost")<{ readonly reason: string }> {}

export interface Listener {
  readonly snapshot: (snapshot: Snapshot) => void;
  readonly log: (event: LogEvent) => void;
  readonly lost: () => void;
}

function dispatch(frame: string, listener: Listener): void {
  let event = "message";
  let data = "";
  for (const line of frame.split("\n")) {
    if (line.startsWith("event: ")) event = line.slice("event: ".length);
    else if (line.startsWith("data: ")) data += line.slice("data: ".length);
  }
  if (event === "tabs") {
    const snapshot = decodeSnapshot(data);
    if (snapshot._tag === "Failure") throw new Outdated();
    listener.snapshot(snapshot.value);
  } else if (event === "log") {
    const log = decodeLog(data);
    if (log._tag === "Failure") throw new Outdated();
    listener.log(log.value);
  }
}

async function within<T>(read: Promise<T>, onSilence: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const silence = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      onSilence();
      reject(new Lost({ reason: "silent" }));
    }, SILENCE_MS);
  });
  try {
    return await Promise.race([read, silence]);
  } finally {
    clearTimeout(timer);
  }
}

async function read(
  token: string,
  tab: string | null,
  listener: Listener,
  signal: AbortSignal,
): Promise<never> {
  const url = tab === null ? "/api/v1/events" : `/api/v1/events?log=${encodeURIComponent(tab)}`;
  const response = await fetch(url, {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
    signal,
  });
  if (response.status === 401) throw new Unauthorized();
  if (!response.ok || response.body === null) {
    throw new Lost({ reason: `status ${response.status}` });
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const chunk = await within(reader.read(), () => void reader.cancel());
    if (chunk.done) throw new Lost({ reason: "closed" });
    buffer += chunk.value;
    for (let end = buffer.indexOf("\n\n"); end >= 0; end = buffer.indexOf("\n\n")) {
      dispatch(buffer.slice(0, end), listener);
      buffer = buffer.slice(end + 2);
    }
  }
}

const backoff = Schedule.min([Schedule.exponential("1 second"), Schedule.spaced("15 seconds")]);

export function follow(
  token: string,
  tab: string | null,
  listener: Listener,
): Effect.Effect<never, Unauthorized | Outdated> {
  return Effect.tryPromise({
    try: (signal) => read(token, tab, listener, signal),
    catch: (error) =>
      error instanceof Unauthorized || error instanceof Outdated || error instanceof Lost
        ? error
        : new Lost({ reason: String(error) }),
  }).pipe(
    Effect.tapError((error) =>
      Effect.sync(() => {
        if (error._tag === "Lost") listener.lost();
      }),
    ),
    Effect.retry({ schedule: backoff, while: (error) => error._tag === "Lost" }),
    Effect.catchTag("Lost", () => Effect.never),
  );
}
