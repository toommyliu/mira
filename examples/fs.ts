import * as Fs from "mira/fs";
import * as S from "mira/schema";

const FOLDER = "examples";

const Save = S.object({ runs: S.number(), last: S.string().optional() });

export default function* () {
  const path = `${FOLDER}/save.json`;
  const save = (yield* Fs.readJson(path, Save)) ?? { runs: 0 };
  console.log(save.last ? `run ${save.runs + 1}, last ran ${save.last}` : "first run");

  const now = new Date().toISOString();
  yield* Fs.writeJson(path, { runs: save.runs + 1, last: now });
  yield* Fs.append(`${FOLDER}/log.txt`, `${now} run ${save.runs + 1}\n`);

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
