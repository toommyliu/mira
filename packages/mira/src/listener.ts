import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Scope from "effect/Scope";

import { drive, type Yielded } from "./drive.ts";
import type { Handler, Listener, Subscription, Work } from "./mira.ts";
import { background, failed, stopping } from "./run.ts";

export const run = <A, RunScope extends Scope.Scope>(
  work: Work<A, RunScope>,
): Yielded<A, RunScope> => (Effect.isEffect(work) ? work : drive(work));

export const checkBackground = () => {
  if (stopping.signal.aborted || background.state._tag === "Closed")
    throw new Error("Cannot start background work during script cleanup.");
};

const requireBackground = Effect.sync(checkBackground);

export const failingTheScript = <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.onExit(effect, (exit) =>
    Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)
      ? Deferred.failCause(failed, exit.cause)
      : Effect.void,
  );

export const listen = <A, E = never>(
  subscribe: Effect.Effect<Subscription<A>, E, Scope.Scope>,
  handler: Handler<A>,
): Effect.Effect<Listener, E> =>
  Effect.gen(function* () {
    yield* requireBackground;
    const { take, close } = yield* subscribe;
    const listener: Listener = {
      stop: () =>
        Effect.withFiber((current) =>
          Effect.ensuring(current === fiber ? Effect.interrupt : Fiber.interrupt(fiber), close()),
        ),
    };
    const loop = Effect.forever(
      Effect.flatMap(take(), (value) =>
        Effect.scoped(Effect.suspend(() => run(handler(value, listener)))),
      ),
    );
    const fiber = yield* Effect.forkScoped(failingTheScript(loop));
    return listener;
  }).pipe(Scope.provide(background));
