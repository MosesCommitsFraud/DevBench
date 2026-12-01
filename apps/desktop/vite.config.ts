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
  // The window injects these files as initialization scripts, so each must be one
  // self-contained classic script, built on its own.
  pack: [{ bridge: "src/bridge.ts" }, { splash: "src/splash.ts" }].map((entry) => ({
    entry,
    format: "iife",
    platform: "browser",
    outDir: "dist",
    dts: false,
    sourcemap: false,
    minify: true,
    clean: false,
    outputOptions: { entryFileNames: "[name].js" },
    deps: { alwaysBundle: () => true, onlyBundle: false },
    // gt-i18n reads an optional log level from `import.meta.env`, which a classic script lacks.
    define: { "import.meta.env": "undefined" },
  })),
});
