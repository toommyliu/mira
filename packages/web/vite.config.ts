import solid from "@solidjs/vite-plugin";
import { defineConfig } from "vite";

const mira = "http://127.0.0.1:47613";

export default defineConfig({
  plugins: [solid()],
  optimizeDeps: { exclude: ["@ui-sdk/core"] },
  build: {
    target: "es2022",
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
  },
  server: {
    proxy: {
      "/api": { target: mira, changeOrigin: true, headers: { origin: mira } },
    },
  },
});
