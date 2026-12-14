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

type Pending = { readonly error: unknown };
type Suspension = [delegate: true, value: Iterable<unknown>] | [delegate: false, value: unknown];

const interruptedYields = new WeakSet<IteratorYieldResult<unknown>>();

function* relay(...[delegate, value]: Suspension): Generator<unknown, unknown, unknown> {
  return delegate ? yield* value : yield value;
}

export function preserveThrow(
  pending: Pending | null,
  ...suspension: Suspension
): Iterable<unknown> {
  if (pending === null && suspension[0]) return suspension[1];
  const iterator = relay(...suspension);
  if (pending === null) return iterator;
  let step: IteratorResult<unknown>;
  return {
    [Symbol.iterator]() {
      return {
        next: (value) => (step = iterator.next(value)),
        throw: (error) => (step = iterator.throw(error)),
        return(value) {
          const closing = !step.done && interruptedYields.has(step);
          step = iterator.return(value);
          if (closing && step.done) Deferred.doneUnsafe(failed, Effect.fail(pending.error));
          return step;
        },
      };
    },
  };
}

const run = <A, R>(
  generator: Driven<A, R>,
  start: (generator: Driven<A, R>) => IteratorResult<Yielded<unknown, R>, A>,
  beforeReturn: Effect.Effect<void> = Effect.void,
): Yielded<A, R> => {
  let suspended: IteratorYieldResult<Yielded<unknown, R>> | undefined;
  const settle = (step: IteratorResult<Yielded<unknown, R>, A>): Yielded<A, R> => {
    if (step.done) return Effect.succeed(step.value);
    suspended = step;
    return Effect.matchCauseEffect(step.value, handlers);
  };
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
  return Effect.onInterrupt(started, () => {
    if (exiting.request !== undefined && suspended) interruptedYields.add(suspended);
    return Effect.andThen(
      beforeReturn,
      Effect.asVoid(run<unknown, R>(generator, (driven) => driven.return(undefined))),
    );
  });
};

export const drive = <A, R>(
  generator: Driven<A, R>,
  beforeReturn?: Effect.Effect<void>,
): Yielded<A, R> => {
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
  return run(generator, (driven) => driven.next(), beforeReturn);
};
