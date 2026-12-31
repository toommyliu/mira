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

export default defineConfig({
  plugins: [solid(), applyThemeBeforePaint],
  optimizeDeps: { exclude: ["@ui-sdk/core"] },
  build: {
    target: "es2022",
    assetsInlineLimit: 0,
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
