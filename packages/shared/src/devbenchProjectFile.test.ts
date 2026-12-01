import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { parseDevBenchProjectFile, DevBenchProjectFileFromJson } from "./devbenchProjectFile.ts";

const decodeJson = Schema.decodeUnknownSync(DevBenchProjectFileFromJson);

describe("DevBenchProjectFileFromJson", () => {
  it("decodes lenient JSONC with comments and trailing commas", () => {
    const decoded = decodeJson(`{
      // team scripts
      "iconPath": "assets/logo.svg",
      "scripts": [
        { "name": "Dev", "command": "pnpm dev", "stopOnSettle": true, },
      ],
    }`);

    expect(decoded.iconPath).toBe("assets/logo.svg");
    expect(decoded.scripts?.[0]).toEqual({ name: "Dev", command: "pnpm dev", stopOnSettle: true });
  });
});

describe("parseDevBenchProjectFile", () => {
  it("reads project defaults from JSONC with a URL in a block comment", () => {
    expect(
      parseDevBenchProjectFile(`{
        /* See https://example.com/schema/devbench.json */
        "defaultThreadEnvMode": "worktree"
      }`),
    ).toEqual({ defaultThreadEnvMode: "worktree" });
  });
});
