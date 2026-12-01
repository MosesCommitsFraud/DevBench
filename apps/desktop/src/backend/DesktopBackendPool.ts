import {
  DESKTOP_UPDATE_IN_PROGRESS_MARKER_FILE,
  DESKTOP_UPDATE_IN_PROGRESS_TTL_MS,
} from "@devbench/contracts";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Ref from "effect/Ref";
import * as FiberHandle from "effect/FiberHandle";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { msg } from "gt-i18n";

import * as FileSystem from "effect/FileSystem";

import * as DesktopBackendManager from "@devbench/desktop-core/DesktopBackendManager";
import * as DesktopBackendRegistry from "@devbench/desktop-core/DesktopBackendRegistry";
import * as DesktopBackendConfiguration from "./DesktopBackendConfiguration.ts";
import * as DesktopBackendRecoveryProcess from "./DesktopBackendRecoveryProcess.ts";
import * as DesktopHomeOwner from "./DesktopHomeOwner.ts";
import * as DesktopEnvironment from "@devbench/desktop-core/DesktopEnvironment";
import * as DesktopObservability from "@devbench/desktop-core/DesktopObservability";
import * as DesktopState from "../app/DesktopState.ts";
import * as DesktopAppSettings from "@devbench/desktop-core/DesktopAppSettings";
import * as DesktopWindow from "../window/DesktopWindow.ts";
import * as ElectronDialog from "../electron/ElectronDialog.ts";
import * as ElectronApp from "../electron/ElectronApp.ts";
import { m } from "../i18n/messages.ts";

const { logInfo: logBackendPoolInfo, logWarning: logBackendPoolWarning } =
  DesktopObservability.makeComponentLogger("desktop-backend-pool");

const makeRecovery = Effect.gen(function* () {
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  const supported =
    environment.platform === "linux" ||
    (environment.platform === "darwin" && environment.isPackaged);
  if (!supported) return undefined;
  const runFork = Effect.runForkWith(yield* Effect.context<never>());
  return DesktopBackendRecoveryProcess.make({
    appDataDirectory: environment.appDataDirectory,
    stateDir: environment.stateDir,
    onRecovery: (pid) =>
      runFork(logBackendPoolInfo("recovering a backend left by a previous desktop", { pid })),
    onError: (operation) =>
      runFork(logBackendPoolWarning("desktop backend recovery failed", { operation })),
  });
});

export const recoverLocalBackend = makeRecovery.pipe(
  Effect.flatMap((recovery) =>
    recovery === undefined ? Effect.void : Effect.promise((signal) => recovery.recover(signal)),
  ),
);

const decodeServerRuntime = Schema.decodeUnknownEffect(
  Schema.fromJsonString(Schema.Struct({ pid: Schema.Number, port: Schema.Number })),
);

export type BackendInstanceId = DesktopBackendManager.BackendInstanceId;
export const BackendInstanceId = DesktopBackendManager.BackendInstanceId;
export const PRIMARY_INSTANCE_ID = DesktopBackendManager.PRIMARY_INSTANCE_ID;
export type DesktopBackendInstance = DesktopBackendManager.DesktopBackendInstance;
export type BackendInstanceSpec = DesktopBackendManager.BackendInstanceSpec;
export const DesktopBackendPoolInstanceAlreadyRegisteredError =
  DesktopBackendRegistry.DesktopBackendPoolInstanceAlreadyRegisteredError;
export const DesktopBackendPoolCannotUnregisterPrimaryError =
  DesktopBackendRegistry.DesktopBackendPoolCannotUnregisterPrimaryError;

export class DesktopBackendPool extends Context.Service<
  DesktopBackendPool,
  DesktopBackendRegistry.DesktopBackendRegistry["Service"] & {
    readonly primary: Effect.Effect<DesktopBackendInstance>;
  }
>()("@devbench/desktop/backend/DesktopBackendPool") {}

export type BackendInstanceFactoryRequirements =
  DesktopBackendRegistry.BackendInstanceFactoryRequirements;

export const layer = Layer.effect(
  DesktopBackendPool,
  Effect.gen(function* () {
    const environment = yield* DesktopEnvironment.DesktopEnvironment;
    const fileSystem = yield* FileSystem.FileSystem;
    const configuration = yield* DesktopBackendConfiguration.DesktopBackendConfiguration;
    const desktopWindow = yield* DesktopWindow.DesktopWindow;
    const electronDialog = yield* ElectronDialog.ElectronDialog;
    const electronApp = yield* ElectronApp.ElectronApp;
    const appSettings = yield* DesktopAppSettings.DesktopAppSettings;
    const { primaryBackendStartup, databaseMigrationProgress } = yield* DesktopState.DesktopState;
    const recovery = yield* makeRecovery;
    const homeOwnerContext = yield* Effect.context<
      FileSystem.FileSystem | Path.Path | DesktopEnvironment.DesktopEnvironment
    >();

    const updateMarkerPath = environment.path.join(
      environment.baseDir,
      "runtime",
      DESKTOP_UPDATE_IN_PROGRESS_MARKER_FILE,
    );
    const serverRuntimePath = environment.path.join(environment.stateDir, "server-runtime.json");
    // The server publishes its runtime after HTTP readiness. Until then an SSH launcher
    // finds nothing to adopt, so dropping the marker earlier lets it start a competing server.
    const releaseUpdateMarker = Effect.fn("desktop.backendPool.releaseUpdateMarker")(function* (
      httpBaseUrl: URL,
      pid: number,
    ) {
      const marker = yield* fileSystem.readFileString(updateMarkerPath).pipe(Effect.option);
      if (Option.isNone(marker)) {
        return;
      }
      yield* fileSystem.readFileString(serverRuntimePath).pipe(
        Effect.flatMap(decodeServerRuntime),
        Effect.map((runtime) => runtime.pid === pid && runtime.port === Number(httpBaseUrl.port)),
        Effect.orElseSucceed(() => false),
        Effect.repeat({
          until: (published) => published,
          schedule: Schedule.spaced(Duration.millis(100)),
        }),
        Effect.timeoutOption(Duration.millis(DESKTOP_UPDATE_IN_PROGRESS_TTL_MS)),
      );
      // A later update may have replaced the marker; that handoff is not ours to end.
      const current = yield* fileSystem.readFileString(updateMarkerPath).pipe(Effect.option);
      if (Option.isSome(current) && current.value === marker.value) {
        yield* fileSystem.remove(updateMarkerPath, { force: true }).pipe(Effect.ignore);
      }
    });
    // One wait at a time: each run's shutdown or readiness ends the previous run's wait.
    const updateMarkerWait = yield* FiberHandle.make<void>();

    // The main window loads during startup and reads the primary endpoint once; a Windows fallback
    // before the first readiness replaces the WSL endpoint it read.
    let primaryWasReady = false;
    let reloadMainOnReady = false;
    const reloadStaleMain = Effect.suspend(() => {
      primaryWasReady = true;
      if (!reloadMainOnReady) return Effect.void;
      reloadMainOnReady = false;
      return desktopWindow.runMainContentsCommand("reload");
    });

    // Persist fatal Windows fallbacks; transient transport failures must preserve the user's WSL preference.
    const handlePrimaryPreflightFailure = Effect.fn("desktop.backendPool.primaryPreflightFailed")(
      function* (failure: DesktopBackendManager.PreflightFailure) {
        const { reason, fatal } = failure;
        if (!primaryWasReady) reloadMainOnReady = true;
        if (!fatal) {
          yield* logBackendPoolWarning(
            "primary WSL preflight retry window exhausted; using Windows for this launch",
            { reason },
          );
          yield* electronDialog.showErrorBox(
            m(msg("WSL backend is still unavailable")),
            `${reason}\n\n${m(msg("DevBench will use the Windows backend for this launch and retry WSL the next time the app starts."))}`,
          );
          yield* appSettings.applyWslWindowsFallbackInMemory;
          return true;
        }

        yield* logBackendPoolWarning("primary WSL preflight failed; falling back to Windows", {
          reason,
        });
        yield* electronDialog.showErrorBox(
          m(msg("WSL backend couldn't start")),
          `${reason}\n\n${m(msg("Falling back to the Windows backend so DevBench can open. Re-enable the WSL backend from Settings > Sharing & access once the WSL distro is fixed."))}`,
        );
        // Clear wslOnly too so enabling WSL cannot restore a failed mode.
        // Keep the in-memory fallback if persistence fails.
        yield* appSettings.applyWslWindowsFallback.pipe(
          Effect.catch((error) =>
            logBackendPoolWarning(
              "failed to persist Windows fallback after WSL preflight failure",
              {
                error: error.message,
              },
            ).pipe(Effect.andThen(appSettings.applyWslWindowsFallbackInMemory)),
          ),
        );
        return true;
      },
    );

    const primary = yield* DesktopBackendManager.makeBackendInstance({
      id: DesktopBackendManager.PRIMARY_INSTANCE_ID,
      // Resolve lazily: startup loads persisted settings after pool initialization.
      label: configuration.resolvePrimaryLabel,
      configResolve: configuration.resolvePrimary,
      ...(recovery === undefined
        ? {}
        : {
            trackProcess: (pid) =>
              Effect.promise(() => recovery.track(pid)).pipe(
                Effect.map((forget) =>
                  forget === undefined ? Effect.void : Effect.promise(forget),
                ),
              ),
          }),
      // Absorb window errors so readiness can reset restartAttempt.
      onReady: (httpBaseUrl, pid) =>
        FiberHandle.run(updateMarkerWait, releaseUpdateMarker(httpBaseUrl, pid)).pipe(
          Effect.andThen(reloadStaleMain),
          Effect.andThen(desktopWindow.handleBackendReady(httpBaseUrl)),
          // Only once the main window exists, so the recovery window never closes into nothing.
          Effect.andThen(SubscriptionRef.set(primaryBackendStartup, { _tag: "Ready" })),
          Effect.catch((error) =>
            logBackendPoolWarning("failed to open main window after backend readiness", {
              error: error.message,
            }),
          ),
        ),
      onStartupFailure: (failure) =>
        SubscriptionRef.set(primaryBackendStartup, { _tag: "Failing", ...failure }),
      onMigrationProgress: (progress) => Ref.set(databaseMigrationProgress, progress),
      onShutdown: () =>
        FiberHandle.clear(updateMarkerWait).pipe(
          Effect.andThen(desktopWindow.handleBackendNotReady),
        ),
      onPreflightFailed: handlePrimaryPreflightFailure,
      onStateDirOwned: () =>
        DesktopHomeOwner.readLiveHomeOwner().pipe(
          Effect.flatMap((owner) =>
            electronDialog.showErrorBox(
              m(msg("This DevBench home is unavailable")),
              DesktopHomeOwner.homeOwnedMessage(owner),
            ),
          ),
          Effect.provideContext(homeOwnerContext),
          Effect.andThen(electronApp.quit),
        ),
    });

    // Instance scopes fork from the pool's, so shutdown runs stop finalizers before the OS kills backends.
    const registry = yield* DesktopBackendRegistry.make({ pinned: [primary] });

    return DesktopBackendPool.of({
      ...registry,
      primary: Effect.succeed(primary),
    });
  }),
);

/** The pool as the shared services see it. */
export const layerRegistry = Layer.effect(
  DesktopBackendRegistry.DesktopBackendRegistry,
  Effect.map(DesktopBackendPool, (pool) => DesktopBackendRegistry.DesktopBackendRegistry.of(pool)),
);

export const layerTest = (
  instances: readonly DesktopBackendInstance[],
): Layer.Layer<DesktopBackendPool> =>
  Layer.effect(
    DesktopBackendPool,
    Effect.gen(function* () {
      if (instances.length === 0) {
        return yield* Effect.die("DesktopBackendPool.layerTest requires at least one instance");
      }
      const byId = new Map<BackendInstanceId, DesktopBackendInstance>(
        instances.map((instance) => [instance.id, instance] as const),
      );
      const primary = instances[0]!;
      return DesktopBackendPool.of({
        get: Effect.fn("DesktopBackendPool.get")(function (id) {
          return Effect.succeed(Option.fromNullishOr(byId.get(id)));
        }),
        list: Effect.succeed(Array.from(byId.values())),
        primary: Effect.succeed(primary),
        register: Effect.fn("DesktopBackendPool.register")(function () {
          return Effect.die("DesktopBackendPool.layerTest does not support register");
        }),
        unregister: Effect.fn("DesktopBackendPool.unregister")(function () {
          return Effect.die("DesktopBackendPool.layerTest does not support unregister");
        }),
      });
    }),
  );
