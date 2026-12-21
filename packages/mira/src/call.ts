import * as Effect from "effect/Effect";

import { send, type Channel } from "./native.ts";
import type { WireArgs } from "./wire.generated.ts";

const failure = (cause: unknown, stack: string | undefined): Error => {
  const message = cause instanceof Error ? cause.message : String(cause);
  const error = cause instanceof RangeError ? new RangeError(message) : new Error(message);
  return Object.assign(error, { stack });
};

const over =
  (channel: Channel) =>
  <A>(request: object | (() => object)): Effect.Effect<A> => {
    const { stack } = new Error();
    return Effect.callback<A>((resume) => {
      try {
        const payload = typeof request === "function" ? request() : request;
        const cancel = send(channel, payload, (settled) => {
          resume(
            "ok" in settled
              ? Effect.succeed(settled.ok as A)
              : Effect.die(failure(settled.error, stack)),
          );
        });
        return Effect.sync(cancel);
      } catch (error) {
        resume(Effect.die(failure(error, stack)));
        return;
      }
    });
  };

const call = over("call");

const envelope = (domain: string, op: string, args?: object) => ({
  ...args,
  domain,
  op,
  toJSON: undefined,
});

export const callDomain =
  <D extends Exclude<keyof WireArgs, "http">>(
    domain: D,
  ): (<A>(...request: WireArgs[D] | [prepare: () => WireArgs[D]]) => Effect.Effect<A>) =>
  <A>(op: WireArgs[D][0] | (() => WireArgs[D]), args?: WireArgs[D][1]) => {
    if (typeof op !== "function") return call<A>(envelope(domain, op, args));
    return call<A>(() => {
      const [operation, fields] = op();
      return envelope(domain, operation, fields);
    });
  };

export const callHttp: <A>(request: WireArgs["http"]) => Effect.Effect<A> = call;

export const ask = over("ask");
