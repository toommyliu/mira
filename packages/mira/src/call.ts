import * as Effect from "effect/Effect";

import { finite } from "./json.ts";
import { encodeRequest, send, type Channel } from "./native.ts";
import {
  wireFields,
  type DialogReply,
  type DialogRequest,
  type Settled,
  type WireArgs,
  type WireReply,
  type WireFields,
  type WireShape,
} from "./wire.generated.ts";

const failure = (cause: unknown, stack: string | undefined): Error => {
  const message = cause instanceof Error ? cause.message : String(cause);
  const error = cause instanceof RangeError ? new RangeError(message) : new Error(message);
  return Object.assign(error, { stack });
};

type Domain = Exclude<keyof WireArgs, "http">;
type Result<D extends Domain, Op> = WireReply[D][Op & keyof WireReply[D]];

type Requests = {
  call: { domain: Domain; op: string } | WireArgs["http"];
  ask: DialogRequest;
};
type Reply<R> = R extends { domain: infer D extends Domain; op: infer Op }
  ? Result<D, Op>
  : R extends WireArgs["http"]
    ? WireReply["http"]
    : R extends DialogRequest
      ? DialogReply[R["op"]]
      : never;

const hasOwn = Object.hasOwn;
const succeeded = <A>(settled: Settled<A>): settled is { readonly ok: A } => hasOwn(settled, "ok");

const over =
  <C extends Channel>(channel: C) =>
  <R extends Requests[C]>(request: R | (() => R) | string): Effect.Effect<Reply<R>> => {
    const { stack } = new Error();
    return Effect.callback<Reply<R>>((resume) => {
      try {
        const payload = typeof request === "function" ? request() : request;
        const cancel = send(channel, payload, (reply) => {
          const settled = reply as Settled<Reply<R>>;
          resume(
            succeeded(settled)
              ? Effect.succeed(settled.ok)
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

export const prepared = <T>(build: () => T): (() => T) => {
  try {
    const value = build();
    return () => value;
  } catch (error) {
    return () => {
      throw error;
    };
  }
};

const isTuple = (shape: WireShape): shape is Extract<WireShape, readonly unknown[]> =>
  Array.isArray(shape);

const pick = (key: string, shape: WireShape, value: unknown): unknown => {
  if (shape === "json") return value;
  if (typeof value === "number") return finite(key, value);
  if (value === null || typeof value === "string" || typeof value === "boolean") return value;
  if (shape === "scalar" || typeof value !== "object")
    throw new TypeError(`Mira can't send ${typeof value} as ${key}`);
  if (!isTuple(shape)) return pickFields(shape, value);
  if (shape.length === 1)
    return shape[0] !== "json" && Array.isArray(value)
      ? value.map((item) => pick(key, shape[0], item))
      : value;
  const [tag, variants] = shape;
  return pickFields(variants[Reflect.get(value, tag)] ?? { [tag]: "scalar" }, value);
};

const pickFields = (fields: WireFields, source: object) => {
  const picked: Record<string, unknown> = Object.create(null);
  for (const key in fields) {
    if (!Object.hasOwn(fields, key)) continue;
    const shape = fields[key];
    const value: unknown = Reflect.get(source, key);
    if (shape !== undefined && value !== undefined) picked[key] = pick(key, shape, value);
  }
  return picked;
};

export type Args<D extends Domain, Op extends WireArgs[D][0]> = NonNullable<
  Extract<WireArgs[D], [Op, ...unknown[]]>[1]
>;

const wire = <D extends Domain, Op extends WireArgs[D][0]>(domain: D, op: Op, args?: object) => {
  const fields = wireFields[domain][op];
  return fields && args ? { domain, op, ...pickFields(fields, args) } : { domain, op };
};

type Request<D extends Domain, Op> = WireArgs[D] & { 0: Op };

export function callDomain<D extends Domain>(domain: D) {
  const fixed: Record<string, string> = Object.create(null);
  function invoke<Op extends WireArgs[D][0]>(
    prepare: () => Request<D, Op>,
  ): Effect.Effect<Result<D, Op>>;
  function invoke<Op extends WireArgs[D][0]>(
    ...request: Request<D, Op>
  ): Effect.Effect<Result<D, Op>>;
  function invoke(request: WireArgs[D][0] | (() => WireArgs[D]), given?: WireArgs[D][1]) {
    if (typeof request === "function") {
      return call(() => {
        const [op, args] = request();
        return wire(domain, op, args);
      });
    }
    let payload;
    try {
      payload =
        given === undefined
          ? (fixed[request] ??= encodeRequest({ domain, op: request }))
          : wire(domain, request, given);
    } catch (error) {
      return call(() => {
        throw error;
      });
    }
    return call(payload);
  }
  return invoke;
}

export const callPatch =
  <D extends Domain, Op extends WireArgs[D][0]>(domain: D, op: Op) =>
  (patch: Omit<Args<D, Op>, "temporary">, options?: { readonly temporary?: boolean }) =>
    call(prepared(() => ({ ...wire(domain, op, patch), temporary: options?.temporary })));

export const callHttp: (request: WireArgs["http"]) => Effect.Effect<WireReply["http"]> = call;

export const ask: <Op extends DialogRequest["op"]>(
  request: DialogRequest & { op: Op },
) => Effect.Effect<DialogReply[Op]> = over("ask");
