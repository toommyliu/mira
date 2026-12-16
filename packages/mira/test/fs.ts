import * as Effect from "effect/Effect";

import * as Fs from "../src/fs.ts";
import * as S from "../src/schema.ts";

const Save = S.object({ runs: S.number(), last: S.string().optional() });

export const typed = Effect.gen(function* () {
  const reads: Effect.Effect<string | undefined, Fs.FileError>[] = ["farm/log.txt"].map(Fs.read);
  const text: string | undefined = yield* Fs.read("farm/log.txt");
  const first: Fs.Chunk | undefined = yield* Fs.read("farm/log.txt", {});
  const chunk = yield* Fs.read("farm/log.txt", { offset: first?.nextOffset ?? 0, maxBytes: 4096 });
  const offset: number | undefined = chunk?.nextOffset;
  // @ts-expect-error a ranged read returns a chunk
  const whole: string | undefined = chunk;

  const save = yield* Fs.readJson("farm/save.json", Save);
  const runs: number | undefined = save?.runs;
  const last: string | undefined = save?.last;
  // @ts-expect-error the file might not exist
  const missing: number = save.runs;
  // @ts-expect-error a key the schema doesn't have
  const kills = save?.kills;

  const updated = yield* Fs.updateJson("farm/save.json", Save, (previous) => ({
    runs: (previous?.runs ?? 0) + 1,
  }));
  const count: number = updated.runs;
  // @ts-expect-error the returned value must match the schema
  yield* Fs.updateJson("farm/save.json", Save, () => ({ runs: "one" }));

  const unchecked = yield* Fs.readJson("farm/save.json");
  // @ts-expect-error without a schema the value is unknown
  const guessed: number = unchecked.runs;

  const names: readonly string[] = (yield* Fs.list()).map((entry) => entry.name);
  return [reads, text, first, offset, whole, runs, last, missing, kills, guessed, count, names];
});
