// The guest link's page (`/g/{device}#{secret}`). Built into ../src/guest-dist,
// which is committed: the server embeds it, so its build needs no Node.
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { resolve } from "path";

export default defineConfig({
  plugins: [svelte()],
  resolve: { alias: { "@": resolve(__dirname, "./src") } },
  build: {
    outDir: "../src/guest-dist",
    emptyOutDir: true,
    cssCodeSplit: false,
    modulePreload: false,
    assetsInlineLimit: 0,
    rolldownOptions: {
      output: { entryFileNames: "guest.js", assetFileNames: "guest.[ext]" },
    },
  },
});
