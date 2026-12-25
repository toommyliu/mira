import * as Effect from "effect/Effect";

import { send, type Channel } from "./native.ts";
import { wireFields, type WireArgs, type WireFields, type WireShape } from "./wire.generated.ts";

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

export const finite = (key: string, value: number): number => {
  if (!Number.isFinite(value)) throw new RangeError(`${key} must be a finite number`);
  return value;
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
    return Array.isArray(value) ? value.map((item) => pick(key, shape[0], item)) : value;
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

type Domain = Exclude<keyof WireArgs, "http">;

export type Args<D extends Domain, Op extends WireArgs[D][0]> = NonNullable<
  Extract<WireArgs[D], [Op, ...unknown[]]>[1]
>;

const wire = (domain: Domain, op: string, args?: object) => {
  const fields = wireFields[domain][op];
  return fields && args ? { domain, op, ...pickFields(fields, args) } : { domain, op };
};

export const callDomain =
  <D extends Domain>(
    domain: D,
  ): (<A>(...request: WireArgs[D] | [prepare: () => WireArgs[D]]) => Effect.Effect<A>) =>
  <A>(request: WireArgs[D][0] | (() => WireArgs[D]), given?: WireArgs[D][1]) =>
    call<A>(
      typeof request === "function"
        ? () => {
            const [op, args] = request();
            return wire(domain, op, args);
          }
        : prepared(() => wire(domain, request, given)),
    );

export const callPatch =
  <D extends Domain, Op extends WireArgs[D][0]>(domain: D, op: Op) =>
  <A>(patch: Omit<Args<D, Op>, "temporary">, options?: { readonly temporary?: boolean }) =>
    call<A>(prepared(() => ({ ...wire(domain, op, patch), temporary: options?.temporary })));

export const callHttp: <A>(request: WireArgs["http"]) => Effect.Effect<A> = call;

export const ask = over("ask");
