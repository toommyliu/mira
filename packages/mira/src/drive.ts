import * as Cause from "effect/Cause";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";
import { SingleShotGen } from "effect/Utils";

import { exiting, failed } from "./run.ts";

export type Yielded<A = unknown, R = Scope.Scope> = Effect.Effect<A, unknown, R>;

type Driven<A, R> = Generator<Yielded<unknown, R>, A, unknown>;

// `yield* effect` hands off to SingleShotGen, which has no `throw`. Throwing into a generator paused
// there would raise "The iterator does not provide a 'throw' method" in place of the error.
Object.defineProperty(SingleShotGen.prototype, "throw", {
  value(error: unknown): never {
    throw error;
  },
});

let closing: symbol | undefined;

export function preserveThrow(error: unknown): () => void {
  const atThrow = closing;
  return () => {
    if (closing !== undefined && closing !== atThrow)
      Deferred.doneUnsafe(failed, Effect.fail(error));
  };
}

const close = <R>(generator: Driven<unknown, R>) => {
  const previous = closing;
  closing = exiting.request === undefined ? undefined : Symbol();
  try {
    return generator.return(undefined);
  } finally {
    closing = previous;
  }
};

const run = <A, R>(
  generator: Driven<A, R>,
  start: (generator: Driven<A, R>) => IteratorResult<Yielded<unknown, R>, A>,
): Yielded<A, R> => {
  const settle = (step: IteratorResult<Yielded<unknown, R>, A>): Yielded<A, R> =>
    step.done ? Effect.succeed(step.value) : Effect.matchCauseEffect(step.value, handlers);
  const handlers = {
    onSuccess: (value: unknown): Yielded<A, R> => {
      try {
        return settle(generator.next(value));
      } catch (error) {
        return Effect.fail(error);
      }
    },
    onFailure: (cause: Cause.Cause<unknown>): Yielded<A, R> => {
      if (Cause.hasInterrupts(cause)) return Effect.failCause(cause);
      try {
        return settle(generator.throw(Cause.squash(cause)));
      } catch (thrown) {
        return Effect.fail(thrown);
      }
    },
  };
  const started = Effect.suspend(() => {
    try {
      return settle(start(generator));
    } catch (error) {
      return Effect.fail(error);
    }
  });
  return Effect.onInterrupt(started, () => Effect.asVoid(run<unknown, R>(generator, close)));
};

export const drive = <A, R>(generator: Driven<A, R>): Yielded<A, R> => {
  if (
    typeof generator?.next !== "function" ||
    typeof generator.throw !== "function" ||
    typeof generator.return !== "function" ||
    typeof generator[Symbol.iterator] !== "function"
  ) {
    return Effect.die(
      new TypeError(
        "A script callback must return a generator or an Effect. Use function* to yield.",
      ),
    );
  }
  return run(generator, (driven) => driven.next());
};
