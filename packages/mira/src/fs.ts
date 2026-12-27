/**
 * Read and write UTF-8 files under `~/Mira/data`, shared across all scripts and tabs.
 *
 * Paths are relative and cannot contain dot-prefixed names. Whole-file reads and writes allow up to 8 MiB.
 * Missing parent folders are created automatically when writing.
 *
 * @module mira/fs
 */
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Native from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";

import { callDomain } from "./call.ts";
import { finite, isRawJSON, parseJson } from "./json.ts";
import { listen } from "./listener.ts";
import type { Handler, Listener } from "./mira.ts";
import { stopping } from "./run.ts";
import type { Field, ParseError } from "./schema.ts";
import type { WireReply } from "./wire.generated.ts";

export type Entry = {
  readonly name: string;
  readonly kind: "file" | "folder";
  /** Size in bytes, or `0` for folders. */
  readonly size: number;
  /** Unix time in milliseconds. */
  readonly modified: number;
};

export type Parser<A> = {
  readonly parse: (input: unknown) => Effect.Effect<A, ParseError>;
};

export class FileError extends Data.TaggedError("FileError")<{
  readonly reason:
    | "invalidPath"
    | "notFile"
    | "notFolder"
    | "folderNotEmpty"
    | "tooLarge"
    | "tooManyEntries"
    | "invalidUtf8"
    | "invalidJson"
    | "invalidShape"
    | "denied"
    | "io";
  readonly path: string;
  readonly message: string;
  readonly cause?: unknown;
}> {}

const fs = callDomain("fs");
// Wait here before copying a queued request into the host.
const files = Semaphore.makeUnsafe(1);

type Failure = Extract<WireReply["fs"]["read"], { ok: false }>;

const result = <A>(
  path: string,
  request: Effect.Effect<Failure | { readonly ok: true; readonly value: A }>,
): Effect.Effect<A, FileError> =>
  request.pipe(
    Effect.flatMap((reply) =>
      reply.ok
        ? Effect.succeed(reply.value)
        : Effect.fail(
            new FileError({
              reason: reply.reason,
              path,
              message: reply.message,
            }),
          ),
    ),
  );

const run = <A>(
  path: string,
  request: Effect.Effect<Failure | { readonly ok: true; readonly value: A }>,
): Effect.Effect<A, FileError> => result(path, files.withPermit(request));

const found = <A>(value: A | null): A | undefined => value ?? undefined;

export type ReadOptions = {
  /** UTF-8 byte offset. Defaults to 0. */
  readonly offset?: number;
  /** 4 bytes to 1 MiB. Defaults to 64 KiB. */
  readonly maxBytes?: number;
};

export type Chunk = {
  readonly text: string;
  readonly nextOffset: number;
  readonly eof: boolean;
};

/**
 * Reads a UTF-8 file or, with options, one chunk. Missing files return `undefined`.
 * Pass `nextOffset` as `offset` to resume, including after the file grows.
 * Invalid ranges throw a `RangeError`. An offset inside a character fails with `invalidUtf8`.
 */
export function read(
  path: string,
  options: ReadOptions,
): Effect.Effect<Chunk | undefined, FileError>;
export function read(path: string): Effect.Effect<string | undefined, FileError>;
export function read(
  path: string,
  options?: ReadOptions,
): Effect.Effect<string | Chunk | undefined, FileError> {
  // Array.map passes its index as the second argument.
  if (typeof options !== "object" || options === null)
    return run(path, fs("read", { path })).pipe(Effect.map(found));
  const { offset = 0, maxBytes = 64 * 1024 } = options;
  if (
    !Number.isSafeInteger(offset) ||
    offset < 0 ||
    !Number.isSafeInteger(maxBytes) ||
    maxBytes < 4 ||
    maxBytes > 1 << 20
  )
    throw new RangeError(
      `couldn't read ${path}: expected a nonnegative byte offset and maxBytes from 4 to 1048576`,
    );
  return run(path, fs("readChunk", { path, offset, maxBytes })).pipe(Effect.map(found));
}

const decodeJson = (path: string, text: string) =>
  Effect.try({
    try: () => parseJson(text),
    catch: (cause) =>
      new FileError({ reason: "invalidJson", path, message: `${path} isn't JSON`, cause }),
  });

/**
 * Reads JSON and optionally validates its shape. Use {@link json} for shared edits.
 * @returns The parsed value, or `undefined` if the file doesn't exist.
 */
export function readJson(path: string): Effect.Effect<unknown, FileError>;
export function readJson<A>(
  path: string,
  schema: Parser<A>,
): Effect.Effect<A | undefined, FileError>;
export function readJson(
  path: string,
  schema?: Parser<unknown>,
): Effect.Effect<unknown, FileError> {
  return read(path).pipe(
    Effect.flatMap((text) => {
      if (text === undefined) return Effect.void;
      const parsed = decodeJson(path, text);
      if (schema === undefined) return parsed;
      return parsed.pipe(
        Effect.flatMap(schema.parse),
        Effect.catchTag("ParseError", (cause) =>
          Effect.fail(
            new FileError({
              reason: "invalidShape",
              path,
              message: `${path} doesn't match its schema:\n${cause.message}`,
              cause,
            }),
          ),
        ),
      );
    }),
  );
}

/** Writes UTF-8 text atomically. */
export const write = (path: string, text: string): Effect.Effect<void, FileError> =>
  run(path, fs("write", { path, text })).pipe(Effect.asVoid);

// Copy only branches with omitted fields so one optional field doesn't duplicate a large save.
function omitUndefined(input: unknown): unknown {
  if (input === null || typeof input !== "object") return input;
  if (Array.isArray(input)) {
    let result: unknown[] | undefined;
    for (let index = 0; index < input.length; index++) {
      const item: unknown = input[index];
      const next = omitUndefined(item);
      if (!Object.is(next, item)) (result ??= input.slice())[index] = next;
    }
    return result ?? input;
  }
  const prototype = Object.getPrototypeOf(input);
  if (prototype !== Object.prototype && prototype !== null) return input;
  const fields = input as Record<string, unknown>;
  let result: Record<string, unknown> | undefined;
  for (const key in fields) {
    if (!Object.hasOwn(fields, key)) continue;
    const field = fields[key];
    if (field === undefined) {
      result ??= { ...fields };
      delete result[key];
    } else {
      const next = omitUndefined(field);
      if (!Object.is(next, field)) (result ??= { ...fields })[key] = next;
    }
  }
  return result ?? input;
}

const invalidJson = (path: string, cause: unknown) =>
  new FileError({
    reason: "invalidJson",
    path,
    message: `couldn't write ${path}: ${cause instanceof Error ? cause.message : String(cause)}`,
    cause,
  });

const encodeJson = (path: string, value: unknown, strict = false) =>
  Effect.try({
    try: () => {
      // JSON.stringify normally changes non-finite numbers to null and silently drops
      // some values. Check them as they are encoded without copying the entire save.
      function jsonField(this: Record<string, unknown>, key: string, value: unknown): unknown {
        if (typeof value === "number") finite(key, value);
        if (
          typeof value === "function" ||
          typeof value === "symbol" ||
          value === undefined ||
          isRawJSON?.(value)
        )
          throw new TypeError(`${key} isn't a JSON value`);
        if (this[key] !== value) throw new TypeError(`${key} changed during JSON encoding`);
        if (value !== null && typeof value === "object" && !Array.isArray(value)) {
          const prototype = Object.getPrototypeOf(value);
          if (prototype !== null && prototype !== Object.prototype)
            throw new TypeError(`${key} isn't a plain object`);
        }
        return value;
      }
      const text: string | undefined = JSON.stringify(value, strict ? jsonField : undefined, 2);
      if (text === undefined) throw new TypeError("the value has no JSON form");
      return `${text}\n`;
    },
    catch: (cause) => invalidJson(path, cause),
  });

export const writeJson = (path: string, value: unknown): Effect.Effect<void, FileError> =>
  encodeJson(path, value).pipe(Effect.flatMap((text) => write(path, text)));

/**
 * Creates a file atomically. Returns false if the name is already taken.
 * Fails with `io` on volumes that cannot publish a file without replacing an existing name.
 */
export const create = (path: string, text: string): Effect.Effect<boolean, FileError> =>
  run(path, fs("create", { path, text }));

/** Another writer kept changing the file through all update attempts. */
export class ConflictError extends Data.TaggedError("ConflictError")<{
  readonly path: string;
  readonly message: string;
}> {}

export type JsonFile<A, Current = A | undefined> = {
  readonly path: string;
  readonly read: () => Effect.Effect<Current, FileError>;
  readonly write: (value: A) => Effect.Effect<void, FileError>;
  readonly create: (value: A) => Effect.Effect<boolean, FileError>;
  /** Supply a pure synchronous callback. It can run again on conflict. Both versions must fit in 1 MiB. */
  readonly update: (
    change: (current: Current) => A,
  ) => Effect.Effect<{ readonly before: Current; readonly after: A }, FileError | ConflictError>;
};

type FileSchema<A> = Field<Native.Decoder<A>>;

/**
 * Binds a file to a schema. Rejects extra object keys to avoid losing fields on update.
 * Use plain JSON values. Optional fields set to `undefined` are omitted.
 * A fallback applies only when the file is missing. Reading it leaves the file missing.
 * Validation uses additional script memory. For large, trusted values, {@link writeJson} skips validation.
 * Updates coordinate with other Mira scripts. External editors can still race a write.
 * Creating a missing file during an update requires the same filesystem support as {@link create}.
 *
 * @example
 * ```ts
 * import * as Fs from "mira/fs";
 * import * as S from "mira/schema";
 *
 * const save = Fs.json("farm/save.json", S.object({ runs: S.number() }), { runs: 0 });
 *
 * export default function* () {
 *   const { after } = yield* save.update(s => ({ runs: s.runs + 1 }));
 *   console.log(after.runs);
 * }
 * ```
 */
export function json<A>(path: string, schema: FileSchema<A>): JsonFile<A>;
export function json<A>(path: string, schema: FileSchema<A>, fallback: NoInfer<A>): JsonFile<A, A>;
export function json<A>(path: string, schema: FileSchema<A>, fallback?: A): JsonFile<A> {
  const decode = Native.decodeUnknownEffect(schema.schema, {
    onExcessProperty: "error",
  });
  const check = (input: unknown) =>
    decode(input).pipe(
      Effect.mapError(
        (cause) =>
          new FileError({
            reason: "invalidShape",
            path,
            message: `${path} doesn't match its schema:\n${cause.message}`,
            cause,
          }),
      ),
    );
  const encode = (input: A) =>
    Effect.try({
      try: () => omitUndefined(input),
      catch: (cause) => invalidJson(path, cause),
    }).pipe(
      // Check supplied entries before accepting an omission. Defer the second
      // decode so a large save doesn't keep both validation results alive.
      Effect.flatMap((value) =>
        Object.is(value, input)
          ? check(value)
          : check(input).pipe(Effect.andThen(Effect.suspend(() => check(value)))),
      ),
      Effect.flatMap((value) => encodeJson(path, value, true)),
    );
  const parse = (text: string) => decodeJson(path, text).pipe(Effect.flatMap(check));
  const current = (text: string | undefined) => {
    if (text !== undefined) return parse(text);
    if (fallback === undefined) return Effect.succeed(fallback);
    return encode(fallback).pipe(Effect.flatMap(parse));
  };
  return {
    path,
    read: () => read(path).pipe(Effect.flatMap(current)),
    write: (input) => encode(input).pipe(Effect.flatMap((text) => write(path, text))),
    create: (input) => encode(input).pipe(Effect.flatMap((text) => create(path, text))),
    update: (change) =>
      Effect.gen(function* () {
        for (let attempt = 0; attempt < 32; attempt++) {
          if (attempt > 1) yield* Effect.sleep(1 + Math.random() * attempt);
          const snapshot = yield* run(path, fs("snapshot", { path }));
          const before = yield* current(snapshot?.text);
          const text = yield* encode(change(before));
          // Avoid parsing oversized output. The host checks the exact UTF-8 byte length.
          if (text.length > 1 << 20)
            return yield* new FileError({
              path,
              reason: "tooLarge",
              message: `couldn't update ${path}: the JSON is larger than 1 MiB`,
            });
          const after = yield* parse(text);
          if (yield* run(path, fs("commit", { path, version: snapshot?.version ?? null, text })))
            return { before, after };
        }
        return yield* new ConflictError({
          path,
          message: `couldn't update ${path}: it kept changing`,
        });
      }),
  };
}

/** Appends UTF-8 text to a file, which may grow past the 8 MiB limit on {@link read}. */
export const append = (path: string, text: string): Effect.Effect<void, FileError> =>
  run(path, fs("append", { path, text })).pipe(Effect.asVoid);

/** Lists entries in a folder (up to 1,000 entries). */
export const list = (path?: string): Effect.Effect<readonly Entry[], FileError> =>
  run(path ?? "", fs("list", { path }));

export const stat = (path: string): Effect.Effect<Entry | undefined, FileError> =>
  run(path, fs("stat", { path })).pipe(Effect.map(found));

export const exists = (path: string): Effect.Effect<boolean, FileError> =>
  stat(path).pipe(Effect.map((entry) => entry !== undefined));

/** Removes a file or an empty folder. */
export const remove = (path: string): Effect.Effect<void, FileError> =>
  run(path, fs("remove", { path })).pipe(Effect.asVoid);

const fileWatch = callDomain("fileWatch");
let lastWatch = 0;

/**
 * Calls the handler with the current entry, then the latest state when file metadata changes.
 * Missing files give `undefined`. Multiple edits can coalesce into one notification.
 * Only changes under the data folder trigger notifications. Watching stops when the script ends
 * or you call `stop()`. A watch that fails after it starts fails the script.
 *
 * @example
 * ```ts
 * import { Script } from "mira";
 * import * as Fs from "mira/fs";
 *
 * export default function* () {
 *   const listener = yield* Fs.watch("settings.json", function* (entry) {
 *     if (entry) console.log(yield* Fs.readJson("settings.json"));
 *   });
 *   yield* Script.sleep("30 seconds");
 *   yield* listener.stop();
 * }
 * ```
 */
export const watch = (
  path: string,
  handler: Handler<Entry | undefined>,
): Effect.Effect<Listener, FileError> =>
  listen(
    Effect.gen(function* () {
      const id = ++lastWatch;
      const release = Effect.suspend(() =>
        stopping.signal.aborted ? Effect.void : fileWatch("close", { id }).pipe(Effect.asVoid),
      );
      const { initial, scope } = yield* Effect.uninterruptibleMask((restore) =>
        Effect.gen(function* () {
          const entry = yield* Effect.onInterrupt(
            restore(result(path, fileWatch("open", { id, path }))),
            () => release,
          );
          const scope = yield* Scope.fork(yield* Effect.scope);
          yield* Scope.addFinalizer(scope, release);
          return { initial: found(entry), scope };
        }),
      );
      const close = Scope.close(scope, Exit.void);
      let first = true;
      const next = result(path, fileWatch("next", { id })).pipe(Effect.map(found), Effect.orDie);
      const take = Effect.suspend(() => {
        if (!first) return next;
        first = false;
        return Effect.succeed(initial);
      });
      return { take: () => take, close: () => close };
    }),
    handler,
  );
