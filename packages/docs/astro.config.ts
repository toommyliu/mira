import { createReadStream } from "node:fs";
import type { IncomingMessage, ServerResponse } from "node:http";
import { extname, join } from "node:path";
import { fileURLToPath } from "node:url";

import mdx from "@astrojs/mdx";
import { satteri } from "@astrojs/markdown-satteri";
import { defineConfig } from "astro/config";

import { prepareReleases, releaseFile } from "./build-versions.ts";
import { features, highlightPlugin, linksPlugin } from "./src/markdown.ts";
import { base, releases, source, unreleased, versions } from "./src/version.ts";

const sources = [join(source, "packages", "mira", "src"), join(source, "script-packages")];
const project = fileURLToPath(new URL("src/reference/project.ts", import.meta.url));
const contentTypes: Readonly<Record<string, string>> = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json",
  ".md": "text/markdown; charset=utf-8",
  ".txt": "text/plain; charset=utf-8",
  ".xml": "application/xml",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".woff2": "font/woff2",
};

export default defineConfig({
  site: "https://usemira.pages.dev",
  base,
  build: { assetsPrefix: "/" },
  server: { allowedHosts: [".ts.net"] },
  markdown: {
    syntaxHighlight: false,
    processor: satteri({ hastPlugins: [highlightPlugin, linksPlugin], features }),
  },
  integrations: [mdx()],
  vite: {
    plugins: [
      {
        name: "mira:serve-releases",
        async configureServer(server) {
          if (releases === undefined) return;
          const sites = await prepareReleases(releases, { versions, unreleased });
          const serve = async (
            request: IncomingMessage,
            response: ServerResponse,
            next: (error?: unknown) => void,
          ) => {
            try {
              const path = decodeURIComponent(new URL(request.url ?? "/", "http://dev").pathname);
              const file = await releaseFile(sites, path);
              if (file === undefined) return next();
              response.setHeader(
                "content-type",
                contentTypes[extname(file)] ?? "application/octet-stream",
              );
              createReadStream(file).on("error", next).pipe(response);
            } catch (error) {
              next(error);
            }
          };
          // Astro's post hook puts middleware in front that answers every page outside base with a 404.
          return () => server.middlewares.stack.unshift({ route: "", handle: serve });
        },
      },
      {
        name: "mira:reload-reference",
        configureServer(server) {
          server.watcher.add(sources);
          server.watcher.on("all", (_event, file) => {
            if (sources.some((source) => file.startsWith(source))) {
              server.watcher.emit("change", project);
            }
          });
        },
      },
    ],
  },
});
