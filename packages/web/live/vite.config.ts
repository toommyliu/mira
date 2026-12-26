import { type Plugin, defineConfig, mergeConfig } from "vite";

import vite from "../vite.config.ts";
import { createProxy } from "./proxy.ts";

function live(): Plugin {
  return {
    name: "mira-live",
    configureServer(server) {
      const proxy = createProxy(47613);
      server.middlewares.use((request, response, next) => {
        if (request.url?.startsWith("/api/")) proxy(request, response);
        else next();
      });
    },
  };
}

export default mergeConfig(
  vite,
  defineConfig({
    cacheDir: "node_modules/.vite/live",
    plugins: [live()],
    server: { port: 5181, strictPort: true },
  }),
);
