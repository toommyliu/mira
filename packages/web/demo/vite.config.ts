import type { IncomingMessage, ServerResponse } from "node:http";
import { text } from "node:stream/consumers";

import { type Plugin, defineConfig, mergeConfig } from "vite";

import { API, SESSION } from "../src/api.ts";
import vite from "../vite.config.ts";
import { inputs, library, servers } from "./library.ts";
import { type Reply, createMira } from "./mira.ts";

type Stream = { response: ServerResponse; tabId: number | null };

function demo(): Plugin {
  const streams = new Map<string, Stream>();
  let opened = 0;

  const emit = (stream: Stream, event: string, data: unknown) =>
    stream.response.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
  const mira = createMira({
    fleet() {
      for (const stream of streams.values()) emit(stream, "fleet", mira.fleet());
    },
    log(event) {
      for (const stream of streams.values()) {
        if (stream.tabId === event.tabId) emit(stream, "log", event);
      }
    },
  });

  function connect(response: ServerResponse) {
    const streamId = `demo-${++opened}`;
    const stream: Stream = { response, tabId: null };
    response.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store" });
    emit(stream, "hello", { api: API, instance: "demo", streamId });
    emit(stream, "fleet", mira.fleet());
    streams.set(streamId, stream);
    response.on("close", () => streams.delete(streamId));
  }

  function follow({ streamId, tabId }: { streamId: string; tabId: number | null }): Reply {
    const stream = streams.get(streamId);
    if (stream === undefined) return { status: 404, body: { error: "This page lost its stream." } };
    stream.tabId = tabId;
    const lines = tabId === null ? null : mira.log(tabId);
    if (lines !== null) emit(stream, "log", { tabId, reset: 0, lines });
    return { status: 204 };
  }

  async function answer(request: IncomingMessage, path: string): Promise<Reply> {
    const script = /^\/api\/v1\/scripts\/([^/]+)\/inputs$/.exec(path)?.[1];
    if (script !== undefined) {
      const found = inputs(decodeURIComponent(script));
      return found === null
        ? { status: 404, body: { error: "Couldn't find that script." } }
        : { status: 200, body: found };
    }
    switch (path) {
      case "/api/v1/scripts":
        return { status: 200, body: library };
      case "/api/v1/servers":
        return { status: 200, body: servers };
      case "/api/v1/pair":
        return { status: 200, body: { token: "demo" } };
      case "/api/v1/events/follow":
        return follow(JSON.parse(await text(request)));
      case "/api/v1/commands":
        return mira.send(JSON.parse(await text(request)));
      case "/api/v1/commands/bulk":
        return mira.sendAll(JSON.parse(await text(request)));
      default:
        return { status: 404 };
    }
  }

  return {
    name: "mira-demo",
    transformIndexHtml: () => [
      {
        tag: "script",
        children: `localStorage.setItem("${SESSION}", '{"token":"demo"}')`,
        injectTo: "head-prepend",
      },
    ],
    configureServer(server) {
      const work = setInterval(() => {
        for (const { response } of streams.values()) response.write(": ping\n\n");
        mira.work();
      }, 2_500);
      server.httpServer?.on("close", () => clearInterval(work));
      server.middlewares.use((request, response, next) => {
        const path = request.url?.split("?")[0] ?? "/";
        if (!path.startsWith("/api/")) return next();
        if (path === "/api/v1/events") return connect(response);
        answer(request, path).then(({ status, body }) => {
          response.writeHead(status, { "Content-Type": "application/json" });
          response.end(body === undefined ? undefined : JSON.stringify(body));
        }, next);
      });
    },
  };
}

export default mergeConfig(
  vite,
  defineConfig({
    cacheDir: "node_modules/.vite/demo",
    plugins: [demo()],
    server: { port: 5180, strictPort: true },
  }),
);
