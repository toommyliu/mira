/** @module mira/http */
import * as Data from "effect/Data";
import * as Durations from "effect/Duration";
import * as Effect from "effect/Effect";

import { callHttp } from "./call.ts";
import { parseJson } from "./json.ts";
import type { Duration } from "./mira.ts";
import type { WireArgs } from "./wire.generated.ts";

export type Method = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS";

export type Options = {
  /** @defaultValue "GET" */
  readonly method?: Method;
  readonly headers?: Readonly<Record<string, string>>;
  /**
   * Total request timeout, including redirects and downloading the response.
   * @defaultValue 20 seconds
   */
  readonly timeout?: Duration;
} & (
  | { readonly body?: string; readonly json?: never }
  | {
      /** JSON body to serialize; sets `Content-Type: application/json` unless already provided. */
      readonly json: unknown;
      readonly body?: never;
    }
);

export type Response = {
  readonly status: number;
  /** `true` for 2xx responses. */
  readonly ok: boolean;
  /** Final URL after redirects. */
  readonly url: string;
  /** Lowercase header names, with repeated values joined by `", "`. */
  readonly headers: Readonly<Record<string, string>>;
  /** Response body as UTF-8 text (up to 8 MiB). */
  readonly text: string;
};

export class RequestError extends Data.TaggedError("RequestError")<{
  readonly reason: "invalidRequest" | "network" | "timeout" | "tooLarge";
  readonly url: string;
  readonly message: string;
}> {}

export class ResponseError extends Data.TaggedError("ResponseError")<{
  readonly reason: "status" | "invalidJson";
  readonly response: Response;
  readonly message: string;
  readonly cause?: unknown;
}> {}

type Reply =
  | ({ readonly ok: true } & Omit<Response, "ok">)
  | {
      readonly ok: false;
      readonly reason: RequestError["reason"];
      readonly message: string;
    };

const timeoutMs = (timeout: Duration | undefined): number | undefined => {
  if (timeout === undefined) return undefined;
  const millis = Durations.toMillis(timeout);
  if (millis < 0) throw new Error("the timeout is negative");
  return Math.min(Math.ceil(millis), Number.MAX_SAFE_INTEGER);
};

const send = (url: string, options: Options): WireArgs["http"] => {
  const { method, timeout } = options;
  const shared = { domain: "http" as const, url, method, timeoutMs: timeoutMs(timeout) };
  if (options.json === undefined)
    return { ...shared, headers: options.headers, body: options.body };
  const typed = Object.keys(options.headers ?? {}).some(
    (name) => name.toLowerCase() === "content-type",
  );
  const headers = typed
    ? options.headers
    : { ...options.headers, "content-type": "application/json" };
  return { ...shared, headers, body: JSON.stringify(options.json) };
};

/**
 * Sends an HTTP request.
 * @returns The response, including 4xx and 5xx status codes.
 *
 * @example
 * ```ts
 * import * as Http from "mira/http";
 *
 * export default function* () {
 *   const response = yield* Http.request("https://jsonplaceholder.typicode.com/todos", {
 *     method: "POST",
 *     json: { title: "Farm Bone Dust", completed: false },
 *   });
 *   if (!response.ok) console.warn("Could not create todo", response.status);
 * }
 * ```
 */
export const request = (
  url: string,
  options: Options = {},
): Effect.Effect<Response, RequestError> =>
  Effect.try({
    try: () => send(url, options),
    catch: (cause) =>
      new RequestError({
        reason: "invalidRequest",
        url,
        message: `couldn't send the request: ${cause instanceof Error ? cause.message : String(cause)}`,
      }),
  }).pipe(
    Effect.flatMap((wire) => callHttp<Reply>(wire)),
    Effect.flatMap((reply) => {
      if (!reply.ok) return Effect.fail(new RequestError({ ...reply, url }));
      const { ok: _, ...response } = reply;
      return Effect.succeed({ ...response, ok: response.status >= 200 && response.status < 300 });
    }),
  );

/**
 * Parses a 2xx response body as JSON.
 *
 * @example
 * ```ts
 * import * as Http from "mira/http";
 * import * as Schema from "mira/schema";
 *
 * const Todo = Schema.object({ title: Schema.string(), completed: Schema.boolean() });
 *
 * export default function* () {
 *   const response = yield* Http.request("https://jsonplaceholder.typicode.com/todos/1");
 *   const data = yield* Http.json(response);
 *   const todo = yield* Todo.parse(data);
 *   console.log(todo.title, todo.completed);
 * }
 * ```
 */
export const json = (response: Response): Effect.Effect<unknown, ResponseError> =>
  response.ok
    ? Effect.try({
        try: () => parseJson(response.text),
        catch: (cause) =>
          new ResponseError({
            reason: "invalidJson",
            response,
            message: `${response.url} didn't respond with JSON`,
            cause,
          }),
      })
    : Effect.fail(
        new ResponseError({
          reason: "status",
          response,
          message: `${response.url} responded with status ${response.status}`,
        }),
      );
