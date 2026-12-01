// @effect-diagnostics nodeBuiltinImport:off globalConsole:off - Standalone build launcher.
/**
 * Builds the Windows installer: the web app and server, the server as the same single-executable
 * runtime the CLI archive ships (so no separate Node install is needed), then `tauri build` with
 * that runtime as a resource. Without TAURI_SIGNING_PRIVATE_KEY the installer is built without
 * updater artifacts.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import packageJson from "../package.json" with { type: "json" };

const appDir = NodePath.resolve(import.meta.dirname, "..");
const repoRoot = NodePath.resolve(appDir, "../..");
// oxlint-disable-next-line devbench/no-global-process-runtime -- A plain launcher script without an Effect runtime.
const isWindows = process.platform === "win32";

// oxlint-disable-next-line devbench/no-global-process-runtime -- A plain launcher script without an Effect runtime.
if (!isWindows || process.arch !== "x64") {
  console.error("The Tauri desktop build is Windows x64 only for now.");
  process.exit(1);
}

const run = (command: string, args: ReadonlyArray<string>, cwd = repoRoot) => {
  console.log(`[desktop-tauri] ${command} ${args.join(" ")}`);
  const result = NodeChildProcess.spawnSync(command, args, { cwd, stdio: "inherit", shell: true });
  if (result.status !== 0) {
    console.error(`[desktop-tauri] ${command} failed (${result.status ?? result.signal}).`);
    process.exit(result.status ?? 1);
  }
};

const version = process.env.DEVBENCH_TAURI_BUILD_VERSION?.trim() || packageJson.version;
const stage = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "devbench-tauri-build-"));
const resourcesServer = NodePath.join(appDir, "resources", "server");

try {
  run("vp", ["pack"], appDir);
  run("vp", ["run", "--filter", "devbench", "build"]);
  run("node", ["apps/server/scripts/cli.ts", "build-exe"]);
  run("cargo", [
    "build",
    "--locked",
    "--release",
    "--manifest-path",
    "native/resource-monitor/Cargo.toml",
  ]);
  const monitorDir = NodePath.join(stage, "resource-monitor");
  NodeFS.mkdirSync(monitorDir, { recursive: true });
  NodeFS.copyFileSync(
    NodePath.join(repoRoot, "native/resource-monitor/target/release/devbench-resource-monitor.exe"),
    NodePath.join(monitorDir, "devbench-resource-monitor.exe"),
  );

  const archiveDir = NodePath.join(stage, "archive");
  run("node", [
    "scripts/build-cli-archive.ts",
    "--platform",
    "win",
    "--arch",
    "x64",
    "--version",
    version,
    "--output-dir",
    archiveDir,
    "--resource-monitor-dir",
    monitorDir,
  ]);
  const archive = NodeFS.readdirSync(archiveDir).find((name) => name.endsWith(".zip"));
  if (archive === undefined) throw new Error(`No CLI archive in ${archiveDir}.`);
  const extractDir = NodePath.join(stage, "extract");
  NodeFS.mkdirSync(extractDir, { recursive: true });
  // bsdtar from System32 reads zip archives; a Git Bash `tar` on PATH would not.
  const systemTar = NodePath.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
  run(`"${systemTar}"`, [
    "-xf",
    `"${NodePath.join(archiveDir, archive)}"`,
    "-C",
    `"${extractDir}"`,
  ]);
  const [root] = NodeFS.readdirSync(extractDir);
  if (root === undefined) throw new Error("The CLI archive was empty.");
  NodeFS.rmSync(resourcesServer, { recursive: true, force: true });
  NodeFS.mkdirSync(NodePath.dirname(resourcesServer), { recursive: true });
  NodeFS.renameSync(NodePath.join(extractDir, root), resourcesServer);

  const signed = Boolean(process.env.TAURI_SIGNING_PRIVATE_KEY);
  if (!signed) {
    console.warn(
      "[desktop-tauri] TAURI_SIGNING_PRIVATE_KEY is not set; building without updater artifacts.",
    );
  }
  const overrides = NodePath.join(stage, "build.conf.json");
  NodeFS.writeFileSync(
    overrides,
    JSON.stringify({ version, ...(signed ? {} : { bundle: { createUpdaterArtifacts: false } }) }),
  );
  // Merged last: code signing in the release workflow, a test update feed for local builds.
  const extraConfig = process.env.DEVBENCH_TAURI_BUILD_CONFIG?.trim();
  run(
    "tauri",
    [
      "build",
      "--config",
      "src-tauri/tauri.release.conf.json",
      "--config",
      `"${overrides}"`,
      ...(extraConfig ? ["--config", `"${NodePath.resolve(extraConfig)}"`] : []),
    ],
    appDir,
  );
} finally {
  NodeFS.rmSync(stage, { recursive: true, force: true });
}
