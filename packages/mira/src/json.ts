import type { Json } from "./mira.ts";

export const parseJson = (text: string): unknown =>
  JSON.parse(text.startsWith("\uFEFF") ? text.slice(1) : text);

export function isJsonObject(input: unknown): input is Readonly<Record<string, Json>> {
  if (typeof input !== "object" || input === null || Array.isArray(input)) return false;
  const ancestors = new Set<object>();
  function valid(value: unknown): boolean {
    if (value === null || typeof value === "string" || typeof value === "boolean") return true;
    if (typeof value !== "object") return Number.isFinite(value);
    if (ancestors.has(value)) return false;
    ancestors.add(value);
    if (Array.isArray(value)) {
      for (const item of value) if (!valid(item)) return false;
    } else {
      const prototype = Object.getPrototypeOf(value);
      if (prototype !== null && prototype !== Object.prototype) return false;
      for (const item of Object.values(value)) if (!valid(item)) return false;
    }
    ancestors.delete(value);
    return true;
  }
  return valid(input);
}
