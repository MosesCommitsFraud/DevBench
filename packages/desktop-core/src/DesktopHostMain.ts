// @effect-diagnostics nodeBuiltinImport:off globalConsole:off -- Process entry: stdout carries the protocol, so console output moves to stderr before anything logs.
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeRuntime from "@effect/platform-node/NodeRuntime";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@devbench/shared/HostProcess";
import * as NetService from "@devbench/shared/Net";
import type * as SecureRandom from "effect/crypto/SecureRandom";
import * as Effect from "effect/Effect";
import * as FetchHttpClient from "effect/http/FetchHttpClient";
import type * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopBackendRegistry from "./DesktopBackendRegistry.ts";
import * as DesktopCliCommand from "./DesktopCliCommand.ts";
import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import * as DesktopHost from "./DesktopHost.ts";
import * as DesktopManagedPolicy from "./DesktopManagedPolicy.ts";
import * as DesktopNetworkInterfaces from "./DesktopNetworkInterfaces.ts";
import * as DesktopObservability from "./DesktopObservability.ts";
import * as DesktopServerExposure from "./DesktopServerExposure.ts";
import * as DesktopSshEnvironment from "./DesktopSshEnvironment.ts";
import * as DesktopSshPasswordPrompts from "./DesktopSshPasswordPrompts.ts";
import * as DesktopWslBackend from "./DesktopWslBackend.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import * as DesktopWslLaunch from "./DesktopWslLaunch.ts";
import * as DesktopWslPrimary from "./DesktopWslPrimary.ts";
import * as DesktopWslServerTree from "./DesktopWslServerTree.ts";

/** Set by the shell that starts the host. */
const APP_VERSION_ENV = "DEVBENCH_DESKTOP_HOST_APP_VERSION";
const PACKAGED_ENV = "DEVBENCH_DESKTOP_HOST_PACKAGED";
/** The Linux runtime archive the shell ships for the WSL backend, if any. */
const WSL_RUNTIME_ENV = "DEVBENCH_DESKTOP_HOST_WSL_RUNTIME";
/** An absolute Linux path for the WSL backend's DEVBENCH_HOME instead of the distro's own. */
const WSL_HOME_ENV = "DEVBENCH_WSL_HOME";

export interface DesktopHostMainOptions {
  /** The Node versions the server supports, for a WSL backend run with the distro's Node. */
  readonly nodeEngineRange: string;
}

const requireForFfi = NodeModule.createRequire(import.meta.url);

const layerEnvironment = Layer.unwrap(
  Effect.gen(function* () {
    const env = yield* HostProcess.Environment;
    const executablePath = yield* HostProcess.ExecutablePath;
    const isPackaged = env[PACKAGED_ENV] === "1";
    // Packaged, the host is the server executable in the app's resources folder.
    const appPath = NodePath.dirname(executablePath);
    return DesktopEnvironment.layer({
      dirname: import.meta.dirname,
      homeDirectory: NodeOS.homedir(),
      platform: yield* HostProcess.Platform,
      processArch: yield* HostProcess.Architecture,
      appVersion: env[APP_VERSION_ENV]?.trim() || "0.0.0",
      appPath,
      isPackaged,
      resourcesPath: NodePath.dirname(appPath),
      runningUnderArm64Translation: false,
    });
  }),
);

const layerSshEnvironment = Layer.unwrap(
  Effect.gen(function* () {
    const environment = yield* DesktopEnvironment.DesktopEnvironment;
    const env = yield* HostProcess.Environment;
    return DesktopSshEnvironment.layer({
      resolveCliRunner: Effect.sync(() =>
        DesktopSshEnvironment.resolveDesktopSshCliRunner(environment, env),
      ),
      resolveLauncherId: yield* Effect.cached(
        DesktopSshEnvironment.readOrCreateLauncherId(
          environment.path.join(environment.stateDir, "ssh-launcher-id"),
        ).pipe(
          Effect.provide(
            yield* Effect.context<FileSystem.FileSystem | SecureRandom.SecureRandom>(),
          ),
        ),
      ),
    });
  }),
);

/** The page's window, as far as the host can reach it: through the shell. */
const layerPromptWindow = Layer.effect(
  DesktopSshPasswordPrompts.DesktopSshPromptWindow,
  Effect.gen(function* () {
    const shell = yield* DesktopHost.DesktopShell;
    const context = yield* Effect.context<never>();
    const runFork = Effect.runForkWith(context);
    const window: DesktopSshPasswordPrompts.SshPromptWindow = {
      isDestroyed: () => false,
      isMinimized: () => false,
      restore: () => {},
      focus: () => {
        runFork(shell.call("revealWindow").pipe(Effect.ignore));
      },
      // The app closes with its only window, and the host with the app.
      once: () => {},
      removeListener: () => {},
      sendPrompt: (request) => {
        runFork(shell.emit(DesktopHost.SSH_PASSWORD_PROMPT_EVENT, request));
      },
      sendSettled: (requestId) => {
        runFork(shell.emit(DesktopHost.SSH_PASSWORD_PROMPT_SETTLED_EVENT, requestId));
      },
    };
    return { main: Effect.succeedSome(window) };
  }),
);

/** The WSL backend runs here, next to the shell's primary server or, in WSL-only mode, as it. */
const layerWslBackend = (options: DesktopHostMainOptions) =>
  Layer.unwrap(
    Effect.gen(function* () {
      const env = yield* HostProcess.Environment;
      const runtimeArchivePath = env[WSL_RUNTIME_ENV]?.trim() || null;
      const devbenchHome = env[WSL_HOME_ENV]?.trim() || null;
      return Layer.merge(DesktopWslBackend.layer, DesktopWslPrimary.layer).pipe(
        Layer.provideMerge(
          Layer.effect(
            DesktopBackendRegistry.DesktopBackendRegistry,
            DesktopBackendRegistry.make(),
          ),
        ),
        Layer.provideMerge(
          DesktopWslLaunch.layerStandalone({
            runtimeArchivePath,
            nodeEngineRange: options.nodeEngineRange,
            devbenchHome: devbenchHome?.startsWith("/") ? devbenchHome : null,
          }).pipe(Layer.provide(DesktopWslServerTree.layer)),
        ),
        Layer.provide(DesktopBackendManager.layerNoChannels),
        Layer.provide(DesktopObservability.layerBackendOutputLogFactory),
      );
    }),
  );

const layerHostServices =
  (options: DesktopHostMainOptions) => (shell: Layer.Layer<DesktopHost.DesktopShell>) =>
    Layer.mergeAll(
      layerSshEnvironment.pipe(
        Layer.provideMerge(
          DesktopSshPasswordPrompts.layer().pipe(Layer.provide(layerPromptWindow)),
        ),
      ),
      layerWslBackend(options),
      DesktopCliCommand.layer,
    ).pipe(
      Layer.provideMerge(
        DesktopServerExposure.layer.pipe(Layer.provide(DesktopNetworkInterfaces.layer)),
      ),
      Layer.provideMerge(DesktopWslEnvironment.layer),
      Layer.provideMerge(DesktopAppSettings.layer),
      Layer.provideMerge(
        DesktopManagedPolicy.layer(async () => requireForFfi("ffi-rs") as typeof import("ffi-rs")),
      ),
      Layer.provideMerge(layerEnvironment),
      Layer.provide(shell),
    );

const layerPlatform = Layer.mergeAll(
  NodeServices.layer,
  NodeCrypto.layer,
  // Single executables cannot load undici from disk; fetch is built in.
  FetchHttpClient.layer,
  NetService.layer,
);

/** Runs the desktop host for the shell that started this process, until it closes stdin. */
export function runDesktopHostMain(options: DesktopHostMainOptions): void {
  console.log = console.error;
  console.info = console.error;
  console.debug = console.error;
  DesktopHost.runDesktopHost(layerHostServices(options)).pipe(
    Effect.scoped,
    Effect.provide(layerPlatform),
    Effect.provideService(Logger.LogToStderr, true),
    Effect.tapCause((cause) => Effect.logError("desktop host stopped", cause)),
    NodeRuntime.runMain,
  );
}
