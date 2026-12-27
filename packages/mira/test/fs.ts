import * as Effect from "effect/Effect";

import * as Fs from "../src/fs.ts";
import * as S from "../src/schema.ts";

const Save = S.object({ runs: S.number(), last: S.string().optional() });

export const typed = Effect.gen(function* () {
  const save = yield* Fs.readJson("farm/save.json", Save);
  const runs: number | undefined = save?.runs;
  const last: string | undefined = save?.last;
  // @ts-expect-error the file might not exist
  const missing: number = save.runs;
  // @ts-expect-error a key the schema doesn't have
  const kills = save?.kills;

  const unchecked = yield* Fs.readJson("farm/save.json");
  // @ts-expect-error without a schema the value is unknown
  const guessed: number = unchecked.runs;

  const names: readonly string[] = (yield* Fs.list()).map((entry) => entry.name);
  return [runs, last, missing, kills, guessed, names];
});

export const shared = Effect.gen(function* () {
  const path = "farm/save.json";
  const saved = Fs.json(path, Save, { runs: 0 });
  const { before, after } = yield* saved.update((current) => ({ runs: current.runs + 1 }));
  const previous: string | undefined = before.last;
  const runs: number = after.runs;
  const first: boolean = yield* saved.create({ runs });
  const missing = yield* Fs.json(path, Save).read();
  // @ts-expect-error a missing file has no value without a fallback
  const last = missing.last;
  // @ts-expect-error a fallback must match the schema
  Fs.json(path, Save, { runs: "zero" });
  // @ts-expect-error writes must match the schema
  yield* saved.write({ last: "now" });
  // @ts-expect-error updates must be synchronous
  yield* saved.update(async (value) => value);
  const [whole] = [path].map(Fs.read);
  const full: string | undefined = yield* whole!;
  const chunk: Fs.Chunk | undefined = yield* Fs.read(path, { maxBytes: 16 });
  return [previous, first, last, full, chunk?.nextOffset];
});

export const watching = Effect.gen(function* () {
  const listener = yield* Fs.watch("config", function* (entry, self) {
    const size: number | undefined = entry?.size;
    if (size === 0) yield* self.stop();
  });
  yield* listener.stop();
});
