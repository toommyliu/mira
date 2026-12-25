import type { Fetched, InputField } from "./api.ts";
import type { InputValue, Values } from "./commands.ts";

function strings(raw: unknown): readonly string[] | null {
  return Array.isArray(raw) && raw.every((item): item is string => typeof item === "string")
    ? raw
    : null;
}

export function valueOf(field: InputField, raw: unknown): InputValue {
  switch (field.kind) {
    case "text":
      return typeof raw === "string" ? raw : field.default;
    case "multiText":
      return strings(raw) ?? field.default;
    case "number":
      if (raw === null) return null;
      return typeof raw === "number" && Number.isFinite(raw) ? raw : field.default;
    case "boolean":
      return typeof raw === "boolean" ? raw : field.default;
    case "select":
      return typeof raw === "string" && field.options.includes(raw) ? raw : field.default;
    case "multiSelect":
      return (strings(raw) ?? field.default).filter((option) => field.options.includes(option));
  }
}

export function initialValues(
  fields: readonly InputField[],
  current: Readonly<Record<string, unknown>>,
  defaults: Readonly<Record<string, unknown>>,
): Values {
  return Object.fromEntries(
    fields.map((field) => [
      field.key,
      valueOf(field, field.key in current ? current[field.key] : defaults[field.key]),
    ]),
  );
}

export function invalid(field: InputField, value: InputValue | undefined): string | null {
  switch (field.kind) {
    case "text":
      return field.required && (typeof value !== "string" || value.trim() === "")
        ? `Enter ${field.label}`
        : null;
    case "multiText": {
      const entries = lines(value);
      if (field.required && entries.length === 0) return `Enter ${field.label}`;
      const repeated = entries.find((line, index) => entries.indexOf(line) !== index);
      return repeated === undefined ? null : `Remove the extra “${repeated}” from ${field.label}`;
    }
    case "number":
      if (typeof value !== "number" || !Number.isFinite(value))
        return `Enter a number for ${field.label}`;
      if (field.integer && !Number.isSafeInteger(value))
        return `${field.label} needs a whole number`;
      if (field.min !== null && value < field.min)
        return `${field.label} needs ${field.min} or more`;
      if (field.max !== null && value > field.max)
        return `${field.label} needs ${field.max} or less`;
      return null;
    case "select":
      return typeof value === "string" && field.options.includes(value)
        ? null
        : `Choose ${field.label}`;
    case "boolean":
    case "multiSelect":
      return null;
  }
}

function lines(value: InputValue | undefined): readonly string[] {
  return typeof value === "object" && value !== null
    ? value.map((line) => line.trim()).filter((line) => line !== "")
    : [];
}

export function cleanValues(fields: readonly InputField[], values: Values): Values {
  return Object.fromEntries(
    fields.flatMap((field) => {
      const value = values[field.key];
      if (value === undefined) return [];
      return [[field.key, field.kind === "multiText" ? lines(value) : value]];
    }),
  );
}

export function sameValues(fields: readonly InputField[], a: Values, b: Values): boolean {
  return JSON.stringify(cleanValues(fields, a)) === JSON.stringify(cleanValues(fields, b));
}

export type Form = {
  readonly fields: readonly InputField[];
  readonly shown: readonly InputField[];
  readonly start: Values;
};

export function missingForm(
  fields: readonly InputField[],
  current: Readonly<Record<string, unknown>>,
  defaults: Readonly<Record<string, unknown>>,
): Form {
  const start = initialValues(fields, current, defaults);
  const missing = fields.filter((field) => invalid(field, start[field.key]) !== null);
  return { fields, shown: missing.length > 0 ? missing : fields, start };
}

export function firstInvalid(fields: readonly InputField[], values: Values): string | null {
  for (const field of fields) {
    const reason = invalid(field, values[field.key]);
    if (reason !== null) return reason;
  }
  return null;
}

export type Loaded<T> = { kind: "loading" } | Fetched<T>;
