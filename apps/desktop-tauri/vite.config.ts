import { defineConfig } from "vite-plus";

export default defineConfig({
  run: {
    tasks: {
      // A local tsbuildinfo is leftover build state, not a typecheck input.
      typecheck: {
        command: "effect-tsgo tsrs --noEmit",
        cache: { input: [{ auto: true }, "!*.tsbuildinfo"] },
      },
    },
  },
  pack: {
    // The window injects this file as an initialization script, so it must be one
    // self-contained classic script.
    entry: { bridge: "src/bridge.ts" },
    format: "iife",
    platform: "browser",
    outDir: "dist",
    dts: false,
    sourcemap: false,
    minify: true,
    clean: true,
    outputOptions: { entryFileNames: "[name].js" },
    deps: { alwaysBundle: () => true, onlyBundle: false },
  },
});
