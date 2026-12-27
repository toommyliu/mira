import * as Fs from "mira/fs";
import * as S from "mira/schema";

const FOLDER = "examples";

const Save = S.object({ runs: S.number(), last: S.string().optional() });

const save = Fs.json(`${FOLDER}/save.json`, Save, { runs: 0 });

export default function* () {
  const now = new Date().toISOString();
  const { before, after } = yield* save.update((s) => ({ runs: s.runs + 1, last: now }));
  console.log(before.last ? `run ${after.runs}, last ran ${before.last}` : "first run");
  yield* Fs.append(`${FOLDER}/log.txt`, `${now} run ${after.runs}\n`);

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
