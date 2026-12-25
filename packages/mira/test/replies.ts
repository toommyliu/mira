import type { Effect } from "effect/Effect";
import type { Equals } from "effect/Types";

import { ask, callDomain, callHttp, callPatch } from "../src/call.ts";
import type * as Fs from "../src/fs.ts";
import type * as Http from "../src/http.ts";
import type * as Sdk from "../src/mira.ts";
import type { DialogRequest, DialogReply, WireArgs, WireReply } from "../src/wire.generated.ts";

type Expect<T extends true> = T;
type Domain = Exclude<keyof WireArgs, "http">;

const player = callDomain("player");
const hp = player("hp");
const position = player(() => ["position"]);
const item = callDomain("inventory")("item", { query: "Gem" });
const update = callPatch("settings", "update")({ customName: null });
const prompt = ask({ op: "prompt", message: "Name?" });
const choose = ask({ op: "choose", message: "Select", choices: ["a"] });

export type Replies = [
  Expect<Equals<keyof WireArgs, keyof WireReply>>,
  Expect<Equals<{ [D in Domain]: WireArgs[D][0] }, { [D in Domain]: keyof WireReply[D] }>>,
  Expect<Equals<DialogRequest["op"], keyof DialogReply>>,
  Expect<Equals<typeof hp, Effect<number>>>,
  Expect<Equals<typeof position, Effect<Sdk.Position | null>>>,
  Expect<Equals<typeof item, Effect<Sdk.Item | null>>>,
  Expect<Equals<typeof update, Effect<Sdk.GameSettings>>>,
  Expect<Equals<typeof prompt, Effect<string | null>>>,
  Expect<Equals<typeof choose, Effect<number | null>>>,
  Expect<Equals<WireReply["questRegistry"]["unregister"], null>>,
  Expect<Equals<ReturnType<typeof Sdk.Quests.unregister>, Effect<void>>>,
  Expect<Equals<ReturnType<typeof Sdk.Auth.logout>, Effect<void>>>,
  Expect<Equals<ReturnType<typeof Sdk.Script.alert>, Effect<void>>>,
  Expect<Equals<ReturnType<typeof Sdk.Combat.getTarget>, Effect<Sdk.Target | null>>>,
  Expect<
    Equals<ReturnType<typeof Sdk.Quests.getRegistered>, Effect<readonly Sdk.RegisteredQuest[]>>
  >,
  Expect<Equals<ReturnType<typeof Sdk.Flash.get<string>>, Effect<string | null>>>,
  Expect<Equals<ReturnType<typeof Sdk.Army.gather<number>>, Effect<readonly number[]>>>,
  Expect<
    Equals<
      Extract<WireReply["fs"]["read"], { ok: false }>["reason"],
      Exclude<Fs.FileError["reason"], "invalidJson" | "invalidShape">
    >
  >,
  Expect<Equals<Extract<WireReply["http"], { ok: false }>["reason"], Http.RequestError["reason"]>>,
];

export const rejected = [
  // @ts-expect-error the reply follows the operation
  player<string>("hp"),
  // @ts-expect-error a deferred request cannot select a different result
  player<"hp">(() => ["position"]),
  // @ts-expect-error selecting an operation keeps the request's field checks
  player("joinMap", { map: "battleon", unknown: true }),
  // @ts-expect-error patch calls return the stored settings
  callPatch("settings", "update")<boolean>({}),
  // @ts-expect-error HTTP callers cannot choose a reply
  callHttp<string>({ domain: "http", url: "https://example.com" }),
  // @ts-expect-error a prompt returns a nullable string
  ask<boolean>({ op: "prompt", message: "Name?" }),
  // @ts-expect-error choose requires its choices
  ask({ op: "choose", message: "Select" }),
];
