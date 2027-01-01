import { fileURLToPath } from "node:url";

import solid from "@solidjs/vite-plugin";
import { type Plugin, defineConfig } from "vite";

const applyThemeBeforePaint: Plugin = {
  name: "apply-theme-before-paint",
  apply: "build",
  transformIndexHtml: {
    order: "post",
    handler: (html) => html.replace("<script ", '<script blocking="render" '),
  },
};

const preloadDashboard: Plugin = {
  name: "preload-dashboard",
  apply: "build",
  buildStart() {
    this.emitFile({
      type: "chunk",
      id: fileURLToPath(new URL("./src/preload.ts", import.meta.url)),
    });
  },
  transformIndexHtml: {
    order: "post",
    handler(html, { bundle }) {
      const chunks = Object.values(bundle ?? {}).filter((file) => file.type === "chunk");
      const preload = chunks.find((chunk) => chunk.name === "preload");
      const shell = chunks.find((chunk) => chunk.name === "shell");
      if (!preload || !shell) throw new Error("Missing dashboard entry");
      const files = [shell.fileName, ...shell.imports].filter((file) => !html.includes(file));
      return [
        {
          tag: "script",
          injectTo: "head",
          attrs: {
            type: "module",
            async: true,
            src: `/${preload.fileName}`,
            "data-shell": files.map((file) => `/${file}`).join(" "),
          },
        },
      ];
    },
  },
};

export default defineConfig({
  plugins: [solid(), applyThemeBeforePaint, preloadDashboard],
  optimizeDeps: { exclude: ["@ui-sdk/core"] },
  build: {
    target: "es2022",
    assetsInlineLimit: 0,
    // Keep edits to the dashboard stylesheet out of JavaScript chunk hashes.
    cssCodeSplit: false,
    modulePreload: { polyfill: false },
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [{ name: "vendor", test: /\/node_modules\//, entriesAware: true }],
        },
      },
    },
  },
});
