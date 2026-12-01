// @effect-diagnostics nodeBuiltinImport:off globalConsole:off - Standalone build launcher.
/**
 * Builds the Windows installer with the server's single-executable runtime and, for the WSL
 * backend, the Linux CLI archive from DEVBENCH_DESKTOP_WSL_RUNTIME (only a Linux host can build
 * it; DEVBENCH_TAURI_WITHOUT_WSL=1 leaves it out). Without TAURI_SIGNING_PRIVATE_KEY there are no
 * updater artifacts.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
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
  console.log(`[desktop] ${command} ${args.join(" ")}`);
  const result = NodeChildProcess.spawnSync(command, args, { cwd, stdio: "inherit", shell: true });
  if (result.status !== 0) {
    console.error(`[desktop] ${command} failed (${result.status ?? result.signal}).`);
    process.exit(result.status ?? 1);
  }
};

const version = process.env.DEVBENCH_TAURI_BUILD_VERSION?.trim() || packageJson.version;
const resourcesServer = NodePath.join(appDir, "resources", "server");
// Matches WSL_RUNTIME_ARCHIVE_NAME in @devbench/desktop-core/DesktopWslLaunch.
const resourcesWslRuntime = NodePath.join(appDir, "resources", "wsl-runtime.tar.gz");
// The temp folder and the checkout can sit on different drives (CI runners use C: and D:),
// where a rename fails with EXDEV; copy and delete then.
function moveDirectory(from: string, to: string): void {
  try {
    NodeFS.renameSync(from, to);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EXDEV") throw error;
    NodeFS.cpSync(from, to, { recursive: true });
    NodeFS.rmSync(from, { recursive: true, force: true });
  }
}

// bsdtar from System32 reads zip archives; a Git Bash `tar` on PATH would not.
const systemTar = NodePath.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");

/**
 * Checks that the archive is a Linux x64 CLI archive the distro can install: one top-level
 * directory with the `devbench` executable and the libatomic it links, then stages it with the
 * SHA-256 the desktop host verifies and names the distro's runtime cache by.
 */
const stageWslRuntime = (archivePath: string) => {
  const listing = NodeChildProcess.spawnSync(systemTar, ["-tzf", archivePath], {
    encoding: "utf8",
    maxBuffer: 256 * 1024 * 1024,
  });
  if (listing.status !== 0) {
    throw new Error(`Could not list the WSL runtime ${archivePath}: ${listing.stderr.trim()}`);
  }
  const members = listing.stdout
    .split(/\r?\n/)
    .map((member) => member.replace(/^\.\//, "").replace(/\/$/, ""))
    .filter((member) => member.length > 0);
  const roots = new Set(members.map((member) => member.split("/")[0]));
  const [root] = roots;
  if (roots.size !== 1 || root === undefined || !/^devbench-.+-linux-x64$/.test(root)) {
    throw new Error(
      `${archivePath} is not a Linux x64 CLI archive (found ${[...roots].join(", ")}).`,
    );
  }
  for (const required of ["devbench", "lib/libatomic.so.1", "node_modules/node-pty"]) {
    if (!members.includes(`${root}/${required}`)) {
      throw new Error(`The WSL runtime ${archivePath} has no ${required}.`);
    }
  }
  NodeFS.mkdirSync(NodePath.dirname(resourcesWslRuntime), { recursive: true });
  NodeFS.copyFileSync(archivePath, resourcesWslRuntime);
  const digest = NodeCrypto.createHash("sha256")
    .update(NodeFS.readFileSync(resourcesWslRuntime))
    .digest("hex");
  NodeFS.writeFileSync(`${resourcesWslRuntime}.sha256`, `${digest}\n`);
  const megabytes = (NodeFS.statSync(resourcesWslRuntime).size / 1024 / 1024).toFixed(1);
  console.log(`[desktop] Staged the WSL runtime ${root} (${megabytes} MB, ${digest}).`);
};

const wslRuntime = process.env.DEVBENCH_DESKTOP_WSL_RUNTIME?.trim();
const withoutWsl = process.env.DEVBENCH_TAURI_WITHOUT_WSL === "1";
if (!wslRuntime && !withoutWsl) {
  console.error(
    "[desktop] Set DEVBENCH_DESKTOP_WSL_RUNTIME to the Linux x64 CLI archive " +
      "(devbench-<version>-linux-x64.tar.gz from scripts/build-cli-archive.ts on Linux), or " +
      "DEVBENCH_TAURI_WITHOUT_WSL=1 to build an installer whose WSL backend cannot start.",
  );
  process.exit(1);
}

const stage = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "devbench-tauri-build-"));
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
  moveDirectory(NodePath.join(extractDir, root), resourcesServer);
  NodeFS.rmSync(resourcesWslRuntime, { force: true });
  NodeFS.rmSync(`${resourcesWslRuntime}.sha256`, { force: true });
  if (wslRuntime) {
    stageWslRuntime(NodePath.resolve(wslRuntime));
  } else {
    console.warn("[desktop] Building without the WSL runtime (DEVBENCH_TAURI_WITHOUT_WSL=1).");
  }

  const signed = Boolean(process.env.TAURI_SIGNING_PRIVATE_KEY);
  if (!signed) {
    console.warn(
      "[desktop] TAURI_SIGNING_PRIVATE_KEY is not set; building without updater artifacts.",
    );
  }
  const overrides = NodePath.join(stage, "build.conf.json");
  NodeFS.writeFileSync(
    overrides,
    JSON.stringify({ version, ...(signed ? {} : { bundle: { createUpdaterArtifacts: false } }) }),
  );
  // Without the runtime, the bundle must not list it; the configs merge as JSON merge patches.
  if (!wslRuntime) {
    NodeFS.writeFileSync(
      NodePath.join(stage, "without-wsl.conf.json"),
      JSON.stringify({
        bundle: {
          resources: {
            "../resources/wsl-runtime.tar.gz": null,
            "../resources/wsl-runtime.tar.gz.sha256": null,
          },
        },
      }),
    );
  }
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
      ...(wslRuntime ? [] : ["--config", `"${NodePath.join(stage, "without-wsl.conf.json")}"`]),
      ...(extraConfig ? ["--config", `"${NodePath.resolve(extraConfig)}"`] : []),
    ],
    appDir,
  );
} finally {
  NodeFS.rmSync(stage, { recursive: true, force: true });
}
