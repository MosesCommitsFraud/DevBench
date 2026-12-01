// @effect-diagnostics nodeBuiltinImport:off - Runs the rendered launcher in a real shell.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as HostProcess from "@devbench/shared/HostProcess";
import { afterEach, describe, expect, it } from "vite-plus/test";

import { renderCliShim } from "./DesktopCliShim.ts";

const directories: Array<string> = [];
afterEach(() => {
  for (const directory of directories.splice(0)) {
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
});

const tempRoot = () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "devbench-cli-shim-"));
  directories.push(root);
  return root;
};

const writeExecutable = (path: string, content: string) => {
  NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
  NodeFS.writeFileSync(path, content, { mode: 0o755 });
};

const writeShim = (root: string, executable: string) => {
  const shim = NodePath.join(root, "bin", "devbench");
  writeExecutable(
    shim,
    renderCliShim({ executable, shimPath: shim, devbenchHome: `${root}/home`, platform: "linux" }),
  );
  return shim;
};

const run = (shim: string, args: ReadonlyArray<string>, env: NodeJS.ProcessEnv = {}) =>
  NodeChildProcess.spawnSync(shim, args, {
    encoding: "utf8",
    env: { PATH: process.env.PATH, ...env },
  });

const REPORTER = [
  "#!/bin/sh",
  'echo "cli=$DEVBENCH_CLI_PATH home=$DEVBENCH_HOME"',
  'printf "%s\\n" "$@"',
  "exit 3",
  "",
].join("\n");

// The Unix launcher is a shell script, which Windows cannot run.
const hasShell = HostProcess.Platform.defaultValue() !== "win32";

describe("renderCliShim", () => {
  it.skipIf(!hasShell)("keeps the install's DevBench home under sudo, unless one is set", () => {
    const root = tempRoot();
    writeExecutable(NodePath.join(root, "app"), REPORTER);
    const shim = writeShim(root, NodePath.join(root, "app"));
    expect(run(shim, []).stdout).toContain(`home=${root}/home`);
    expect(run(shim, [], { DEVBENCH_HOME: "/elsewhere" }).stdout).toContain("home=/elsewhere");
    const relative = NodeChildProcess.spawnSync("./bin/devbench", [], {
      cwd: root,
      encoding: "utf8",
    });
    expect(relative.stdout).toContain(`cli=${shim}`);
  });

  it.skipIf(!hasShell)("runs the installed executable with the arguments", () => {
    const root = tempRoot();
    const executable = NodePath.join(root, "opt", "DevBench's", "devbench");
    writeExecutable(executable, REPORTER);
    const shim = writeShim(root, executable);
    const result = run(shim, ["browser", "setup"]);
    expect(result.status).toBe(3);
    expect(result.stdout.split("\n").slice(1)).toEqual(["browser", "setup", ""]);
  });

  it.skipIf(!hasShell)("reports a moved install", () => {
    const root = tempRoot();
    const shim = writeShim(root, NodePath.join(root, "gone"));
    const result = run(shim, []);
    expect(result.status).toBe(127);
    expect(result.stderr).toContain("DevBench has moved or been removed");
  });

  it("writes a Windows launcher that keeps cmd from reinterpreting paths", () => {
    const executable = "C:\\Apps\\R&whoami&X 100%\\!CHANNEL!\\devbench.exe";
    const script = renderCliShim({
      executable,
      shimPath: "C:\\Users\\José\\.devbench\\bin\\devbench.cmd",
      devbenchHome: "C:\\Users\\José\\.devbench",
      platform: "win32",
    });
    const lines = script.split("\r\n");
    expect(lines).toContain("setlocal EnableExtensions DisableDelayedExpansion");
    expect(lines).toContain("chcp 65001 >nul");
    expect(lines).toContain(
      'if exist "C:\\Apps\\R&whoami&X 100%%\\!CHANNEL!\\devbench.exe" goto run',
    );
    expect(lines).toContain('"C:\\Apps\\R&whoami&X 100%%\\!CHANNEL!\\devbench.exe" %*');
    const bare = lines.filter(
      (line) => line.includes("whoami") && !/"[^"]*whoami[^"]*"/.test(line),
    );
    expect(bare).toEqual([]);
    expect(lines).toContain(
      'set "DEVBENCH_CLI_PATH=C:\\Users\\José\\.devbench\\bin\\devbench.cmd"',
    );
  });

  it("switches the codepage only for non-ASCII paths", () => {
    const lines = renderCliShim({
      executable: "C:\\Apps\\DevBench\\devbench.exe",
      shimPath: "C:\\Users\\Ada\\.devbench\\bin\\devbench.cmd",
      devbenchHome: "C:\\Users\\Ada\\.devbench",
      platform: "win32",
    }).split("\r\n");
    expect(lines).toContain('"C:\\Apps\\DevBench\\devbench.exe" %*');
    expect(lines.some((line) => line.includes("chcp"))).toBe(false);
  });
});
