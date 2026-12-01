// @effect-diagnostics nodeBuiltinImport:off globalConsole:off globalTimers:off globalFetch:off - Standalone dev launcher.
/**
 * Starts the web app's Vite server on loopback, then `tauri dev` pointed at it. The shell
 * starts the DevBench server itself. Stops Vite when the app exits.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

const appDir = NodePath.resolve(import.meta.dirname, "..");
const webDir = NodePath.resolve(appDir, "../web");
// oxlint-disable-next-line devbench/no-global-process-runtime -- A plain launcher script without an Effect runtime.
const isWindows = process.platform === "win32";
const host = "127.0.0.1";

const portIsFree = (port: number) =>
  new Promise<boolean>((resolve) => {
    const server = NodeNet.createServer();
    server.once("error", () => resolve(false));
    server.listen(port, host, () => server.close(() => resolve(true)));
  });

const pickPort = async (start: number) => {
  for (let port = start; port < start + 100; port += 1) {
    if (await portIsFree(port)) return port;
  }
  throw new Error(`No free port near ${start} for the web dev server.`);
};

const run = (
  command: string,
  args: ReadonlyArray<string>,
  options: NodeChildProcess.SpawnOptions,
) => NodeChildProcess.spawn(command, args, { stdio: "inherit", shell: isWindows, ...options });

const waitForHttp = async (url: string, child: NodeChildProcess.ChildProcess) => {
  while (child.exitCode === null) {
    try {
      await fetch(url);
      return;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
  }
  throw new Error("The web dev server exited before it was ready.");
};

const stopTree = (child: NodeChildProcess.ChildProcess) => {
  if (child.pid === undefined || child.exitCode !== null) return;
  if (isWindows) {
    NodeChildProcess.spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], {
      stdio: "ignore",
    });
  } else {
    child.kill("SIGTERM");
  }
};

const build = NodeChildProcess.spawnSync("vp", ["pack"], {
  cwd: appDir,
  stdio: "inherit",
  shell: isWindows,
});
if (build.status !== 0) process.exit(build.status ?? 1);

const webPort = await pickPort(Number(process.env.DEVBENCH_TAURI_WEB_PORT ?? 5743));
const devUrl = `http://${host}:${webPort}`;
// The bridge hands the app its server URLs. Without VITE_DEV_SERVER_URL the app calls that
// server directly instead of through the Vite proxy, which targets the default port.
const {
  VITE_HTTP_URL: _http,
  VITE_WS_URL: _ws,
  VITE_DEV_SERVER_URL: _devServer,
  DEVBENCH_SINGLE_ORIGIN_DEV: _single,
  ...env
} = process.env;
const vite = run("vp", ["dev"], {
  cwd: webDir,
  env: { ...env, PORT: String(webPort), HOST: host },
});
const stop = () => stopTree(vite);
process.on("exit", stop);
process.on("SIGINT", () => process.exit(130));
process.on("SIGTERM", () => process.exit(143));

await waitForHttp(devUrl, vite);
// A file, not inline JSON: the Windows shell would strip the quotes.
const configPath = NodePath.join(NodeOS.tmpdir(), `devbench-tauri-dev-${process.pid}.json`);
NodeFS.writeFileSync(configPath, JSON.stringify({ build: { devUrl } }));
process.on("exit", () => NodeFS.rmSync(configPath, { force: true }));
const tauri = run("tauri", ["dev", "--config", configPath, ...process.argv.slice(2)], {
  cwd: appDir,
  env: { ...env },
});
tauri.on("exit", (code) => {
  stop();
  process.exit(code ?? 0);
});
