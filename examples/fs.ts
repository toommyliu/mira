import * as Fs from "mira/fs";
import * as S from "mira/schema";

const FOLDER = "examples";

const Save = S.object({ runs: S.number(), last: S.string().optional() });

export default function* () {
  const path = `${FOLDER}/save.json`;
  const now = new Date().toISOString();
  const save = yield* Fs.updateJson(path, Save, (previous) => ({
    runs: (previous?.runs ?? 0) + 1,
    last: now,
  }));
  console.log(save.runs === 1 ? "first run" : `run ${save.runs}`);
  yield* Fs.append(`${FOLDER}/log.txt`, `${now} run ${save.runs}\n`);

  for (const entry of yield* Fs.list(FOLDER)) {
    const changed = new Date(entry.modified).toISOString();
    console.log(`${entry.name}: ${entry.kind}, ${entry.size} bytes, changed ${changed}`);
  }

  try {
    yield* Fs.read("../outside.txt");
  } catch (error) {
    if (!(error instanceof Fs.FileError)) throw error;
    console.log(`${error.reason}: ${error.message}`);
  }
}
