use super::*;
use crate::scripting::fs as files;

fn run_files(folder: &Folder) -> Finished {
    let root = folder.0.path().join("data");
    start(
        folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| match request {
            Request::Fs(request) => Some(Ok(files::serve_now(&root, request.clone()))),
            _ => panic!("unexpected request: {request:?}"),
        }),
    )
    .finish()
}

#[test]
fn concurrent_save_increments_survive_creation_and_replacement() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

const Save = S.object({ runs: S.number() });
export default function* () {
  const save = yield* Fs.json("save.json", Save).update((previous) => ({
    runs: (previous?.runs ?? 0) + 1,
  }));
  console.log(save.after.runs);
}
"#,
    )]);
    let root = folder.0.path().join("data");
    let tab = || {
        let root = root.clone();
        let (tx, rx) = mpsc::channel();
        let first = std::cell::Cell::new(true);
        let script = start(
            &folder,
            "main.ts",
            Limits::default(),
            Box::new(move |message| {
                if let ToPlayer::Call(call) = message {
                    let Request::Fs(request) = call.request else {
                        panic!()
                    };
                    let result = files::serve_now(&root, request);
                    if first.replace(false) {
                        tx.send((call.reply, result)).unwrap();
                    } else {
                        call.reply.send(Ok(result));
                    }
                }
            }),
        );
        let (reply, read) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        move || {
            reply.send(Ok(read));
            let finished = script.finish();
            assert_eq!(finished.outcome, Outcome::Completed);
            finished.logs
        }
    };
    for (first, second) in [("1", "2"), ("3", "4")] {
        let a = tab();
        let b = tab();
        assert_eq!(a(), [first]);
        assert_eq!(b(), [second]);
    }
    assert_eq!(
        fs::read_to_string(root.join("save.json")).unwrap(),
        "{\n  \"runs\": 4\n}\n"
    );
}

#[test]
fn oversized_updates_fail_without_creating_or_overwriting_the_file() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const limit = 1024 * 1024;
  const save = (path, update) => Fs.json(path, S.string()).update(update);
  yield* save("exact", () => "🌍" + "a".repeat(limit - 7));
  console.log((yield* save("exact", (s) => s)).after.length);
  const slashes = "\\".repeat(524285) + "ud8";
  yield* save("escapes", () => slashes);
  console.log((yield* save("escapes", (s) => s)).after === slashes);
  for (const [path, update] of [
    ["missing", () => "Ā" + "a".repeat(8 * limit - 5)],
    ["exact", (s) => s + "a"],
    ["large", () => { throw new Error("read an oversized file"); }],
  ]) {
    try {
      yield* save(path, update);
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(error.path, error.reason);
    }
  }
}
"#,
    )]);
    let data = folder.0.path().join("data");
    fs::create_dir(&data).unwrap();
    let oversized = format!("\"{}\"\n", "b".repeat((1 << 20) - 2));
    fs::write(data.join("large"), &oversized).unwrap();
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "1048571",
            "true",
            "missing tooLarge",
            "exact tooLarge",
            "large tooLarge"
        ]
    );
    assert!(!data.join("missing").exists());
    assert_eq!(fs::metadata(data.join("exact")).unwrap().len(), 1 << 20);
    assert_eq!(fs::read_to_string(data.join("large")).unwrap(), oversized);
}

#[test]
fn a_contended_update_fails_without_overwriting_the_other_writer() {
    let folder = Folder::new(&[
        (
            "main.ts",
            r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  try {
    yield* Fs.json("count.json", S.number()).update(() => -1);
  } catch (error) {
    if (!(error instanceof Fs.ConflictError)) throw error;
    console.log(error.path);
  }
}
"#,
        ),
        ("data/count.json", "0"),
    ]);
    let data = folder.0.path().join("data");
    let path = data.join("count.json");
    let finished = start(
        &folder,
        "main.ts",
        Limits::default(),
        FakePlayer::default().answering(move |request, _| {
            let Request::Fs(request) = request else {
                panic!()
            };
            let reply = files::serve_now(&data, request.clone());
            if matches!(request, files::Request::Snapshot { .. }) {
                crate::data_file::write(&data.join("count.json"), b"1").unwrap();
            }
            Some(Ok(reply))
        }),
    )
    .finish();
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["count.json"]);
    assert_eq!(fs::read_to_string(path).unwrap(), "1");
}

#[test]
fn a_script_resumes_text_reads_at_byte_offsets_even_after_eof() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";

export default function* () {
  const path = "log.txt";
  console.log(String(yield* Fs.read(path, {})));
  yield* Fs.write(path, "");
  const show = (chunk) => console.log(`${JSON.stringify(chunk.text)} ${chunk.nextOffset} ${chunk.eof}`);
  show(yield* Fs.read(path, {}));
  yield* Fs.append(path, "aå🌍日!");
  for (const read of [path].map(Fs.read)) console.log(yield* read);
  let offset = 0;
  for (;;) {
    const chunk = yield* Fs.read(path, { offset, maxBytes: 4 });
    show(chunk);
    offset = chunk.nextOffset;
    if (chunk.eof) break;
  }
  show(yield* Fs.read(path, { offset }));
  show(yield* Fs.read(path, { offset: 2 ** 32 }));
  yield* Fs.append(path, "more");
  show(yield* Fs.read(path, { offset }));

  for (const options of [
    { offset: -1 }, { offset: 0.5 }, { offset: 2 ** 53 }, { offset: NaN },
    { maxBytes: 0 }, { maxBytes: 3 }, { maxBytes: 4.5 }, { maxBytes: 8 * 1024 * 1024 + 1 },
  ]) {
    try {
      yield* Fs.read(path, options);
      throw new Error("accepted an invalid range");
    } catch (error) {
      if (!(error instanceof RangeError))
        throw error;
    }
  }
}
"#,
    )]);
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "undefined",
            r#""" 0 true"#,
            "aå🌍日!",
            r#""aå" 3 false"#,
            r#""🌍" 7 false"#,
            r#""日!" 11 true"#,
            r#""" 11 true"#,
            r#""" 4294967296 true"#,
            r#""more" 15 true"#,
        ]
    );
}

#[test]
fn bound_json_validates_both_sides_and_preserves_unknown_fields_on_disk() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const path = "save.json";
  const Save = S.object({ player: S.object({ runs: S.number() }) });
  const save = Fs.json(path, Save, { player: { runs: 0 } });
  console.log((yield* save.read()).player.runs, yield* Fs.exists(path));
  console.log(yield* save.create({player: {runs: 1}}), yield* Fs.create(path, "bad"));
  const { before, after } = yield* save.update(s => ({player: {runs: s.player.runs + 1}}));
  console.log(before.player.runs, after.player.runs);
  const unchecked = Fs.json(path, S.unknown());
  for (const edit of [
    unchecked.update(() => ({ runs: NaN })),
    Fs.json(path, S.object({ runs: S.unknown() })).write({ runs: undefined }),
    save.update(() => ({ player: { runs: Infinity } })),
  ]) {
    try {
      yield* edit;
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(error.reason);
    }
  }
  console.log((yield* save.read()).player.runs);
  yield* Fs.write(path, '\uFEFF{"player":{"runs":3,"rank":8}}');
  console.log((yield* Fs.readJson(path, Save)).player.runs);
  try {
    yield* save.update(() => { throw new Error("ignored new keys"); });
  } catch (error) {
    if (!(error instanceof Fs.FileError)) throw error;
    console.log(error.reason);
  }
  console.log((yield* Fs.readJson(path)).player.rank);
}
"#,
    )]);
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(
        finished.logs,
        [
            "0 false",
            "true false",
            "1 2",
            "invalidJson",
            "invalidShape",
            "invalidShape",
            "2",
            "3",
            "invalidShape",
            "8"
        ]
    );
}

#[test]
fn undefined_record_values_cannot_erase_a_saved_entry() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const counts = Fs.json("counts.json", S.record(S.number()));
  yield* counts.write({ gold: 5 });
  try {
    yield* counts.update(s => ({ ...s, gold: s.silver }));
  } catch (error) {
    if (!(error instanceof Fs.FileError)) throw error;
    console.log(error.reason);
  }
  console.log((yield* counts.read()).gold);
}
"#,
    )]);
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["invalidShape", "5"]);
}

#[test]
fn carrying_an_absent_optional_field_keeps_it_absent() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const schema = S.object({ runs: S.number(), last: S.string().optional() });
  const save = Fs.json("save.json", schema, { runs: 0, last: undefined });
  const initial = yield* save.read();
  console.log(yield* save.create({ runs: initial.runs, last: initial.last }));
  yield* save.write({ runs: 1, last: undefined });
  const { after } = yield* save.update(s => ({ runs: s.runs + 1, last: s.last }));
  console.log(after.runs, Object.hasOwn(after, "last"));
}
"#,
    )]);
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true", "2 false"]);
}

#[test]
fn a_large_schema_mismatch_returns_a_catchable_error() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const row = S.object({ id: S.number() });
  for (const schema of [S.array(row), row]) {
    try {
      yield* Fs.json("rows.json", schema).read();
    } catch (error) {
      if (!(error instanceof Fs.FileError)) throw error;
      console.log(error.reason, error.message.length < 512);
    }
  }
}
"#,
    )]);
    let data = folder.0.path().join("data");
    fs::create_dir(&data).unwrap();
    let row = r#"{"id":1,"new":true}"#;
    fs::write(
        data.join("rows.json"),
        format!("[{}]", vec![row; 40_000].join(",")),
    )
    .unwrap();
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["invalidShape true", "invalidShape true"]);
}

#[test]
fn large_bound_writes_fit_the_default_script_heap() {
    let folder = Folder::new(&[(
        "main.ts",
        r#"import * as Fs from "mira/fs";
import * as S from "mira/schema";

export default function* () {
  const schema = S.array(S.object({
    id: S.number(), name: S.string(), count: S.number(), last: S.string().optional(),
  }));
  const rows = Array.from({ length: 80000 }, (_, id) => ({
    id, name: "log entry " + id, count: 1, last: undefined,
  }));
  Object.freeze(rows[0]);
  Object.freeze(rows);
  yield* Fs.json("rows.json", schema).write(rows);
  console.log(yield* Fs.json("copy.json", schema).create(rows));
}
"#,
    )]);
    let finished = run_files(&folder);
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["true"]);
    let data = folder.0.path().join("data");
    let size = fs::metadata(data.join("rows.json")).unwrap().len();
    assert!(size > 5 * 1024 * 1024);
    assert_eq!(fs::metadata(data.join("copy.json")).unwrap().len(), size);
}

#[test]
fn a_watch_can_read_its_file_and_stop_with_a_change_pending() {
    use files::watch::Request as Watch;
    let player = FakePlayer::default();
    let finished = play(
        r#"import { Deferred } from "effect";
import * as Fs from "mira/fs";

export default function* () {
  const seen = yield* Deferred.make();
  const listener = yield* Fs.watch("save", function* (entry) {
    if (!entry) {
      console.log("missing");
      return;
    }
    console.log(entry.name, yield* Fs.read("save"));
    yield* Deferred.succeed(seen, undefined);
  });
  yield* Deferred.await(seen);
  yield* Fs.write("save", "next");
  yield* listener.stop();
  yield* listener.stop();
  console.log("stopped");
}
"#,
        {
            let first = std::cell::Cell::new(true);
            player.answering(move |request, held| {
                let value = match request {
                    Request::FileWatch(Watch::Open { .. }) => json!(null),
                    Request::FileWatch(Watch::Next { .. }) if first.replace(false) => {
                        json!({"name":"save","kind":"file","size":3,"modified":1})
                    }
                    Request::FileWatch(Watch::Next { .. }) => {
                        if let Some(write) = held.pop() {
                            write.reply.send(Ok(json!({"ok":true,"value":null})));
                        }
                        return None;
                    }
                    Request::FileWatch(Watch::Close { .. }) => return Some(Ok(json!(null))),
                    Request::Fs(files::Request::Read { .. }) => json!("one"),
                    // Finish the write only while the listener is waiting on the host.
                    Request::Fs(files::Request::Write { .. }) if held.is_empty() => return None,
                    Request::Fs(files::Request::Write { .. }) => json!(null),
                    _ => panic!("unexpected request: {request:?}"),
                };
                Some(Ok(json!({"ok":true,"value":value})))
            })
        },
    );
    assert_eq!(finished.outcome, Outcome::Completed);
    assert_eq!(finished.logs, ["missing", "save one", "stopped"]);
    let cleanup = player
        .seen()
        .into_iter()
        .filter_map(|event| match event {
            Seen::Cancel(_) => Some("cancel"),
            Seen::Call(_, Request::FileWatch(Watch::Close { .. })) => Some("close"),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(cleanup, ["cancel", "close"]);
}
