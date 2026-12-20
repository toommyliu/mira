import * as Effect from "effect/Effect";

import { send, type Channel } from "./native.ts";
import type { WireArgs } from "./wire.generated.ts";

const failure = (message: string, stack: string | undefined): Error =>
  Object.assign(new Error(message), { stack });

const over =
  (channel: Channel) =>
  <A>(request: object): Effect.Effect<A> => {
    const { stack } = new Error();
    return Effect.callback<A>((resume) => {
      try {
        const cancel = send(channel, request, (settled) => {
          resume(
            "ok" in settled
              ? Effect.succeed(settled.ok as A)
              : Effect.die(failure(settled.error, stack)),
          );
        });
        return Effect.sync(cancel);
      } catch (error) {
        resume(Effect.die(failure(error instanceof Error ? error.message : String(error), stack)));
        return;
      }
    });
  };

const call = over("call");

export const callDomain =
  <D extends Exclude<keyof WireArgs, "http">>(
    domain: D,
  ): (<A>(...request: WireArgs[D]) => Effect.Effect<A>) =>
  <A>(op: WireArgs[D][0], args?: WireArgs[D][1]) =>
    call<A>({ domain, op, ...args });

export const callHttp: <A>(request: WireArgs["http"]) => Effect.Effect<A> = call;

export const ask = over("ask");
