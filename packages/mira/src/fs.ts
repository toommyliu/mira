/**
 * Read and write files from your scripts.
 *
 * Every path is relative to the `Mira/data` folder in your home folder, with `/` between folders:
 * `"my-script/save.json"` is `~/Mira/data/my-script/save.json`. All scripts and tabs share that
 * folder, so keep a script's files in a folder of its own. Names can't start with a dot.
 *
 * Files hold UTF-8 text. `read` and `write` take up to 8 MiB at a time.
 *
 * @module mira/fs
 */
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";

import { call } from "./call.ts";
import type { ParseError } from "./schema.ts";

export type Entry = {
  readonly name: string;
  readonly kind: "file" | "folder";
  /** In bytes. 0 for a folder. */
  readonly size: number;
  /** When it last changed, in milliseconds since 1970, as `Date.now()` counts. */
  readonly modified: number;
};

/** Anything with a `parse`, such as a schema from `mira/schema`. */
export type Parser<A> = {
  readonly parse: (input: unknown) => Effect.Effect<A, ParseError>;
};

/** A file or folder couldn't be read or changed. */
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

/**
 * Reads a file's text, or `undefined` when there's no such file.
 *
 * @example
 * ```ts
 * import * as Fs from "mira/fs";
 *
 * export default function* () {
 *   const names = (yield* Fs.read("my-script/friends.txt"))?.split("\n") ?? [];
 * }
 * ```
 */
export const read = (path: string): Effect.Effect<string | undefined, FileError> =>
  run<string | null>("read", path).pipe(Effect.map(found));

/**
 * Reads a JSON file, or `undefined` when there's no such file. Pass a schema to check the value
 * and get it typed; a file that doesn't match fails with `invalidShape`.
 *
 * @example
 * ```ts
 * import * as Fs from "mira/fs";
 * import * as S from "mira/schema";
 *
 * const Save = S.object({ runs: S.number() });
 *
 * export default function* () {
 *   const save = (yield* Fs.readJson("my-script/save.json", Save)) ?? { runs: 0 };
 *   yield* Fs.writeJson("my-script/save.json", { runs: save.runs + 1 });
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
        try: (): unknown => JSON.parse(text),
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

/**
 * Replaces a file's text, creating the file and its folders when they're missing. Other tabs
 * reading the file see the old text or the new text, never part of each.
 */
export const write = (path: string, text: string): Effect.Effect<void, FileError> =>
  run<null>("write", path, { text }).pipe(Effect.asVoid);

/** Replaces a file with `value` as indented JSON, the way `write` replaces text. */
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

/**
 * Adds text to the end of a file, creating the file and its folders when they're missing. Text
 * appended from several tabs at once doesn't mix.
 *
 * A file can grow past 8 MiB this way, and `read` then fails with `tooLarge`. A script that reads
 * its log back should check `stat` and start a new file before the log gets that big.
 *
 * @example
 * ```ts
 * import * as Fs from "mira/fs";
 *
 * export default function* () {
 *   yield* Fs.append("my-script/log.txt", `${new Date().toISOString()} finished a run\n`);
 * }
 * ```
 */
export const append = (path: string, text: string): Effect.Effect<void, FileError> =>
  run<null>("append", path, { text }).pipe(Effect.asVoid);

/**
 * Lists a folder by name, or the data folder when `path` is left out. A missing folder lists as
 * empty. Folders with more than 1,000 entries fail with `tooManyEntries`.
 */
export const list = (path?: string): Effect.Effect<readonly Entry[], FileError> =>
  run<readonly Entry[]>("list", path);

/** Describes a file or folder, or returns `undefined` when there's nothing at `path`. */
export const stat = (path: string): Effect.Effect<Entry | undefined, FileError> =>
  run<Entry | null>("stat", path).pipe(Effect.map(found));

export const exists = (path: string): Effect.Effect<boolean, FileError> =>
  stat(path).pipe(Effect.map((entry) => entry !== undefined));

/** Removes a file or an empty folder. Removing what isn't there does nothing. */
export const remove = (path: string): Effect.Effect<void, FileError> =>
  run<null>("remove", path).pipe(Effect.asVoid);
