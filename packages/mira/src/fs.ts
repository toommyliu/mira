/**
 * Read and write UTF-8 files under `~/Mira/data`, shared across all scripts and tabs.
 *
 * Paths are relative, cannot contain dot-prefixed names, and each call handles up to 8 MiB.
 * Missing parent folders are created automatically when writing.
 *
 * @module mira/fs
 */
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Semaphore from "effect/Semaphore";

import { callDomain } from "./call.ts";
import { parseJson } from "./json.ts";
import type { ParseError } from "./schema.ts";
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

const run = <A>(
  path: string,
  request: Effect.Effect<Failure | { readonly ok: true; readonly value: A }>,
): Effect.Effect<A, FileError> =>
  files.withPermit(request).pipe(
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

const found = <A>(value: A | null): A | undefined => value ?? undefined;

/**
 * Reads a UTF-8 file.
 * @returns The file contents, or `undefined` if it doesn't exist.
 */
export const read = (path: string): Effect.Effect<string | undefined, FileError> =>
  run(path, fs("read", { path })).pipe(Effect.map(found));

/**
 * Reads and parses a JSON file, validating against `schema` when provided.
 * @returns The parsed value, or `undefined` if the file doesn't exist.
 *
 * @example
 * ```ts
 * import * as Fs from "mira/fs";
 * import * as Schema from "mira/schema";
 *
 * const path = "farm/save.json";
 * const Save = Schema.object({ runs: Schema.number().int().min(0) });
 *
 * export default function* () {
 *   const save = (yield* Fs.readJson(path, Save)) ?? { runs: 0 };
 *   yield* Fs.writeJson(path, { runs: save.runs + 1 });
 * }
 * ```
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
      const parsed = Effect.try({
        try: () => parseJson(text),
        catch: (cause) =>
          new FileError({ reason: "invalidJson", path, message: `${path} isn't JSON`, cause }),
      });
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

export const writeJson = (path: string, value: unknown): Effect.Effect<void, FileError> =>
  Effect.try({
    try: () => {
      const text: string | undefined = JSON.stringify(value, null, 2);
      if (text === undefined) throw new TypeError("the value has no JSON form");
      return `${text}\n`;
    },
    catch: (cause) =>
      new FileError({
        reason: "invalidJson",
        path,
        message: `couldn't write ${path}: ${cause instanceof Error ? cause.message : String(cause)}`,
        cause,
      }),
  }).pipe(Effect.flatMap((text) => write(path, text)));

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
