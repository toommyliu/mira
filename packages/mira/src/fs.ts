/**
 * Paths are relative to `~/Mira/data`, shared by all scripts and tabs.
 * Names can't start with a dot.
 *
 * UTF-8 text, up to 8 MiB per call. Writes create missing folders.
 *
 * @module mira/fs
 */
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";

import { call } from "./call.ts";
import { parseJson } from "./json.ts";
import type { ParseError } from "./schema.ts";

export type Entry = {
  readonly name: string;
  readonly kind: "file" | "folder";
  /** Bytes, or `0` for folders. */
  readonly size: number;
  /** Unix time in milliseconds. */
  readonly modified: number;
};

export type Chunk = {
  readonly text: string;
  readonly nextOffset: number;
  /** True when this read reached the current end of the file. */
  readonly eof: boolean;
};

export type Parser<A> = {
  readonly parse: (input: unknown) => Effect.Effect<A, ParseError>;
};

export class FileError extends Data.TaggedError("FileError")<{
  readonly reason:
    | "invalidPath"
    | "invalidRange"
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

type Reply<A> =
  | { readonly ok: true; readonly value: A }
  | { readonly ok: false; readonly reason: FileError["reason"]; readonly message: string };

const run = <A>(op: string, path: string | undefined, rest?: object): Effect.Effect<A, FileError> =>
  call<Reply<A>>({ domain: "fs", op, path, ...rest }).pipe(
    Effect.flatMap((reply) =>
      reply.ok
        ? Effect.succeed(reply.value)
        : Effect.fail(
            new FileError({ reason: reply.reason, path: path ?? "", message: reply.message }),
          ),
    ),
  );

const found = <A>(value: A | null): A | undefined => value ?? undefined;

export type ReadOptions = {
  /** Start at this UTF-8 byte offset. Defaults to 0. */
  readonly offset?: number;
  /** 4 bytes to 8 MiB. Defaults to 64 KiB. Chunks are capped at 1 MiB. */
  readonly maxBytes?: number;
};

/**
 * Reads the whole file or, with options, one UTF-8 chunk. Missing files return `undefined`.
 * Pass `nextOffset` as `offset` to continue.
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
  if (typeof options !== "object" || options === null)
    return run<string | null>("read", path).pipe(Effect.map(found));
  const { offset = 0, maxBytes = 64 * 1024 } = options;
  if (
    !Number.isSafeInteger(offset) ||
    offset < 0 ||
    !Number.isSafeInteger(maxBytes) ||
    maxBytes < 0
  )
    return Effect.fail(
      new FileError({
        reason: "invalidRange",
        path,
        message: `couldn't read ${path}: offset and maxBytes must be nonnegative safe integers`,
      }),
    );
  return run<Chunk | null>("read", path, { range: { offset, maxBytes } }).pipe(Effect.map(found));
}

/**
 * A schema mismatch fails with `invalidShape`.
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

/** Other tabs never see a partial write. */
export const write = (path: string, text: string): Effect.Effect<void, FileError> =>
  run<null>("write", path, { text }).pipe(Effect.asVoid);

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

/** Concurrent appends don't interleave. Use `read(path, { offset })` for files over 8 MiB. */
export const append = (path: string, text: string): Effect.Effect<void, FileError> =>
  run<null>("append", path, { text }).pipe(Effect.asVoid);

/** Fails with `tooManyEntries` above 1,000 entries. */
export const list = (path?: string): Effect.Effect<readonly Entry[], FileError> =>
  run<readonly Entry[]>("list", path);

export const stat = (path: string): Effect.Effect<Entry | undefined, FileError> =>
  run<Entry | null>("stat", path).pipe(Effect.map(found));

export const exists = (path: string): Effect.Effect<boolean, FileError> =>
  stat(path).pipe(Effect.map((entry) => entry !== undefined));

/** Folders must be empty. */
export const remove = (path: string): Effect.Effect<void, FileError> =>
  run<null>("remove", path).pipe(Effect.asVoid);
