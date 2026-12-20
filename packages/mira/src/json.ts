import type { Json } from "./mira.ts";

export const parseJson = (text: string): unknown =>
  JSON.parse(text.startsWith("\uFEFF") ? text.slice(1) : text);

type JsonObject = Record<string, Json>;

const isRawJson = (JSON as { isRawJSON?: (value: unknown) => boolean }).isRawJSON;

function invalid(path: string, reason: string): never {
  throw new TypeError(`Invalid JSON packet at ${path}: ${reason}`);
}

function read(value: object, key: string | number, path: string): unknown {
  try {
    return Reflect.get(value, key);
  } catch (error) {
    return invalid(path, error instanceof Error ? error.message : String(error));
  }
}

export function snapshotJsonObject(input: unknown): JsonObject {
  const seen = new Map<object, JsonObject | Json[] | null>();

  function copy(value: unknown, path: string): JsonObject | Json[] | Exclude<Json, object> {
    if (value === null || typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number") {
      if (!Number.isFinite(value)) invalid(path, String(value));
      return value;
    }
    if (typeof value !== "object") return invalid(path, typeof value);
    if (isRawJson?.(value)) invalid(path, "raw JSON");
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

  const result = copy(input, "data");
  if (result === null || typeof result !== "object" || Array.isArray(result))
    invalid("data", "expected a JSON object");
  return result;
}
