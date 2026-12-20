import { callDomain, callHttp } from "../src/call.ts";

export const rejected = [
  // @ts-expect-error only deserializable ScriptRequest domains are callable
  callDomain("skua"),
  // @ts-expect-error Flash operations are checked like every other domain
  callDomain("flash")("invalid", { path: "example" }),
  // @ts-expect-error writes require text
  callDomain("fs")("write", { path: "log.txt" }),
  // @ts-expect-error the temporary flag defaults to false and cannot be null
  callDomain("dropRegistry")("configure", { temporary: null }),
  // @ts-expect-error only quest configuration accepts acceptRewards
  callDomain("boostRegistry")("configure", { acceptRewards: true }),
  // @ts-expect-error durations must already be converted to milliseconds
  callDomain("combat")("kill", {
    query: "Frogzard",
    profile: { onCooldown: "wait", steps: [{ skill: 1, pauseAfter: "1 second" }] },
  }),
  // @ts-expect-error HTTP requests have no operation tag
  callHttp({ domain: "http", op: "get", url: "https://example.com" }),
];
