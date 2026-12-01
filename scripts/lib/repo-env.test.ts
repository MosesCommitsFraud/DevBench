// @effect-diagnostics nodeBuiltinImport:off - Tests exercise root env file precedence directly.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { loadRepoEnv } from "./repo-env.ts";

const temporaryDirectories: string[] = [];

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
});

describe("loadRepoEnv", () => {
  it("applies process, root local, and root precedence in that order", () => {
    const repoRoot = makeTemporaryDirectory();
    NodeFS.writeFileSync(
      NodePath.join(repoRoot, ".env"),
      "DEVBENCH_SAMPLE=root\nDEVBENCH_ROOT_ONLY=root\n",
    );
    NodeFS.writeFileSync(NodePath.join(repoRoot, ".env.local"), "DEVBENCH_SAMPLE=local\n");

    expect(loadRepoEnv({ baseEnv: {}, repoRoot })).toMatchObject({
      DEVBENCH_SAMPLE: "local",
      DEVBENCH_ROOT_ONLY: "root",
    });
    expect(loadRepoEnv({ baseEnv: { DEVBENCH_SAMPLE: "ci" }, repoRoot })).toMatchObject({
      DEVBENCH_SAMPLE: "ci",
      DEVBENCH_ROOT_ONLY: "root",
    });
  });
});

function makeTemporaryDirectory() {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "devbench-repo-env-"));
  temporaryDirectories.push(directory);
  return directory;
}
