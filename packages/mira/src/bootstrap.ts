import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Logger from "effect/Logger";
import type * as LogLevel from "effect/LogLevel";
import * as References from "effect/References";
import * as Scope from "effect/Scope";

import { callDomain } from "./call.ts";
import { drive, type Yielded } from "./drive.ts";
import { connected } from "./native.ts";
import { background, exited, exiting, failed, stopping, type ExitRequest } from "./run.ts";

export { preserveThrow } from "./drive.ts";

type Settle = {
  (outcome: "completed" | "stopped"): void;
  (outcome: "exited", request: ExitRequest): void;
  (outcome: "failed", error: Error): void;
  (outcome: "failed", message: string, stack?: string): void;
};

type ConsoleLevel = "debug" | "info" | "warn" | "error";

declare const console: Record<ConsoleLevel, (...values: unknown[]) => void>;
declare const Error: ErrorConstructor & { isError(value: unknown): value is Error };

const isError = Error.isError;
const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;

const consoleLevel = (level: LogLevel.LogLevel): ConsoleLevel => {
  switch (level) {
    case "Fatal":
    case "Error":
      return "error";
    case "Warn":
      return "warn";
    case "Info":
      return "info";
    default:
      return "debug";
  }
};

const logger = Logger.make<unknown, void>(({ logLevel, message, cause, fiber }) => {
  const parts = Array.isArray(message) ? [...message] : [message];
  if (cause.reasons.length > 0) parts.push(Cause.pretty(cause));
  const annotations = fiber.getRef(References.CurrentLogAnnotations);
  if (Object.keys(annotations).length > 0) parts.push(annotations);
  console[consoleLevel(logLevel)](...parts);
});

const closeBackground = Scope.close(background, Exit.void);
let closing: Fiber.Fiber<void> | undefined;

// Start shutdown before Effect finalizers run. The main generator waits for it before returning.
const interruptBackground = () => {
  if (background.state._tag === "Open") closing = Effect.runFork(closeBackground);
};

const stopBackground = Effect.suspend(() =>
  closing === undefined ? closeBackground : Fiber.join(closing),
);

const program = (exported: unknown): Yielded | undefined => {
  if (Effect.isEffect(exported)) return exported as Yielded;
  if (exported instanceof GeneratorFunction) {
    const body = exported as () => Generator<Yielded, unknown, unknown>;
    return Effect.suspend(() => drive(body(), stopBackground));
  }
  return undefined;
};

export function start(exported: unknown, settle: Settle): () => void {
  const root = program(exported);
  if (root === undefined) {
    settle("failed", "The default export must be a generator function or an Effect.");
    return () => {};
  }
  const watched = Effect.onError(root, (cause) =>
    Cause.hasInterrupts(cause) && !Cause.hasInterruptsOnly(cause)
      ? Deferred.failCause(failed, cause)
      : Effect.void,
  );
  stopping.signal.addEventListener("abort", interruptBackground, { once: true });
  const failure = Deferred.await(failed).pipe(
    Effect.onError(() => Effect.sync(interruptBackground)),
  );
  const ended = Effect.raceAllFirst([watched, failure, Deferred.await(exited)]).pipe(
    Effect.ensuring(stopBackground),
    Effect.scoped,
    Effect.provideService(References.CurrentLoggers, new Set([logger])),
    Effect.provideService(References.MinimumLogLevel, "Trace"),
  );
  const fiber = Effect.runFork(
    Effect.uninterruptibleMask((restore) =>
      Effect.flatMap(Effect.exit(restore(ended)), (result) => {
        if (Deferred.isDoneUnsafe(failed)) return Deferred.await(failed);
        const request = exiting.request;
        if (
          request === undefined ||
          (Exit.isFailure(result) && !Cause.hasInterruptsOnly(result.cause))
        ) {
          return result;
        }
        if (!request.logout) return Effect.void;
        if (!connected().beginLogout())
          return Effect.die(new Error("Script.exit cleanup timed out"));
        const logout = callDomain("auth")("logout").pipe(Effect.asVoid);
        return request.closeTab ? Effect.andThen(logout, Effect.sleep("1 second")) : logout;
      }),
    ),
  );
  fiber.addObserver((exit) => {
    stopping.abort();
    const request = exiting.request;
    if (Exit.isSuccess(exit)) {
      return request === undefined ? settle("completed") : settle("exited", request);
    }
    if (Cause.hasInterruptsOnly(exit.cause)) {
      return request === undefined ? settle("stopped") : settle("exited", request);
    }
    const error = Cause.squash(exit.cause);
    if (isError(error)) return settle("failed", error);
    const message = String(error instanceof Error ? error.message : error).toWellFormed();
    const stack = error instanceof Error ? error.stack : Cause.pretty(exit.cause);
    if (typeof stack === "string") return settle("failed", message, stack.toWellFormed());
    settle("failed", message);
  });
  return () => {
    stopping.abort();
    Effect.runFork(Fiber.interrupt(fiber));
  };
}
