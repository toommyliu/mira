import type { Json } from "./mira.ts";

export const parseJson = (text: string): unknown =>
  JSON.parse(text.startsWith("\uFEFF") ? text.slice(1) : text);

type JsonObject = Record<string, Json>;

const {
  isRawJSON,
}: JSON & {
  isRawJSON?: (value: unknown) => value is { readonly rawJSON: string };
} = JSON;

export const finite = (key: string, value: number): number => {
  if (!Number.isFinite(value)) throw new RangeError(`${key} must be a finite number, got ${value}`);
  return value;
};

function invalid(path: string, reason: string): never {
  throw new TypeError(`Invalid JSON at ${path}: ${reason}`);
}

function read(value: object, key: string | number, path: string): unknown {
  try {
    return Reflect.get(value, key);
  } catch (error) {
    return invalid(path, error instanceof Error ? error.message : String(error));
  }
}

export function snapshotJson(input: unknown, kind: "packet"): JsonObject;
export function snapshotJson(input: readonly Json[], kind: "args"): Json[];
export function snapshotJson(input: Json): Json;
export function snapshotJson(input: unknown, kind: "packet" | "args" | "value" = "value") {
  let seen: Map<object, JsonObject | Json[] | null> | undefined;

  function copy(value: unknown, path: string): JsonObject | Json[] | Exclude<Json, object> {
    if (value === null || typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number") return finite(path, value);
    if (typeof value !== "object") return invalid(path, typeof value);
    if (isRawJSON?.(value)) {
      if (kind === "packet") invalid(path, "raw JSON");
      const raw: unknown = JSON.parse(value.rawJSON);
      if (typeof raw === "number") finite(path, raw);
      return value;
    }
    seen ??= new Map();
    const previous = seen.get(value);
    if (previous === null) return invalid(path, "cycle");
    if (previous !== undefined) return previous;
    seen.set(value, null);
    const hook = read(value, "toJSON", path + ".toJSON");
    if (typeof hook === "function") invalid(path + ".toJSON", "function");

    if (Array.isArray(value)) {
      const result: Json[] = [];
      Object.defineProperty(result, "toJSON", { value: undefined });
      const length = value.length;
      for (let i = 0; i < length; i++) {
        const field = `${path}[${i}]`;
        if (!Object.hasOwn(value, i)) invalid(field, "sparse array");
        result.push(copy(read(value, i, field), field));
      }
      seen.set(value, result);
      return result;
    }

    const prototype = Object.getPrototypeOf(value);
    if (prototype !== null && prototype !== Object.prototype)
      invalid(path, "expected a plain object");
    const result: JsonObject = Object.create(null);
    for (const key of Object.keys(value)) {
      const field = path + "." + key;
      const item = key === "toJSON" ? hook : read(value, key, field);
      if (item !== undefined) result[key] = copy(item, field);
    }
    seen.set(value, result);
    return result;
  }

  const result = copy(input, kind === "packet" ? "data" : kind);
  if (kind === "packet" && (result === null || typeof result !== "object" || Array.isArray(result)))
    invalid("data", "expected a JSON object");
  return result;
}
