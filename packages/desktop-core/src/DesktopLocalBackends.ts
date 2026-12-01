import {
  PRIMARY_LOCAL_ENVIRONMENT_ID,
  type DesktopEnvironmentBootstrap,
  type PickFolderOptions,
} from "@devbench/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import type * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import {
  extractDistroFromUncPath,
  resolveWslPickFolderDefaultPath,
  wslUncPathToLinuxPath,
} from "./wslPathParsing.ts";

/** Environment ids of WSL backends: `wsl:<distro>`, or `wsl:default` for the default distro. */
export const WSL_INSTANCE_ID_PREFIX = "wsl:";

const toWebSocketBaseUrl = (httpBaseUrl: URL): string => {
  const url = new URL(httpBaseUrl.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  return url.href;
};

/**
 * What the page connects to for each running backend. A secondary backend that is still starting
 * is listed without endpoints; one whose preflight stopped it is left out.
 */
export const describeBootstraps = Effect.fn("desktop.localBackends.describeBootstraps")(function* <
  E,
  R,
>(
  instances: ReadonlyArray<DesktopBackendManager.DesktopBackendInstance>,
  currentBootstrapToken: Effect.Effect<string, E, R>,
): Effect.fn.Return<DesktopEnvironmentBootstrap[], E, R> {
  const bootstraps: DesktopEnvironmentBootstrap[] = [];
  for (const instance of instances) {
    const isPrimary = instance.id === PRIMARY_LOCAL_ENVIRONMENT_ID;
    const config = yield* instance.currentConfig;
    const snapshot = yield* instance.snapshot;
    if (Option.isNone(config) || Option.isSome(config.value.preflightFailure)) {
      const fatalPreflight =
        Option.isSome(config) &&
        Option.isSome(config.value.preflightFailure) &&
        config.value.preflightFailure.value.fatal;
      const stoppedPreflight =
        Option.isSome(config) &&
        Option.isSome(config.value.preflightFailure) &&
        (!snapshot.desiredRunning || !snapshot.restartScheduled);
      if (isPrimary || fatalPreflight || stoppedPreflight) continue;
      bootstraps.push({
        id: instance.id,
        label: yield* instance.label,
        runningDistro: null,
        httpBaseUrl: null,
        wsBaseUrl: null,
      });
      continue;
    }
    const { bootstrap, httpBaseUrl } = config.value;
    const runningDistro = config.value.runningDistro ?? null;
    bootstraps.push({
      id: instance.id,
      label: runningDistro === null ? yield* instance.label : `WSL (${runningDistro})`,
      runningDistro,
      httpBaseUrl: httpBaseUrl.href,
      wsBaseUrl: toWebSocketBaseUrl(httpBaseUrl),
      // The page uses this token with httpBaseUrl once the backend has reported ready.
      // Use the current window's derived token; the launch config's token may be stale.
      ...(!snapshot.ready
        ? {}
        : bootstrap.desktopBootstrapSecret
          ? { bootstrapToken: yield* currentBootstrapToken }
          : bootstrap.desktopBootstrapToken
            ? { bootstrapToken: bootstrap.desktopBootstrapToken }
            : {}),
    });
  }
  return bootstraps;
});

/** The distro a WSL environment id names; null for the default distro and for other ids. */
export function wslDistroOfEnvironmentId(environmentId: string): string | null {
  if (!environmentId.startsWith(WSL_INSTANCE_ID_PREFIX)) {
    return null;
  }
  const suffix = environmentId.slice(WSL_INSTANCE_ID_PREFIX.length);
  return suffix === "default" || suffix.length === 0 ? null : suffix;
}

// Ask the distro: its automount root is configurable, so /mnt/<drive> is only the default.
export const windowsPathToWsl = Effect.fn("desktop.localBackends.windowsPathToWsl")(function* (
  distro: string | null,
  windowsPath: string,
) {
  const linuxUncPath = wslUncPathToLinuxPath(windowsPath);
  if (linuxUncPath !== null) return Option.some(linuxUncPath);
  const wslEnvironment = yield* DesktopWslEnvironment.DesktopWslEnvironment;
  return yield* wslEnvironment.windowsToWslPath(
    extractDistroFromUncPath(windowsPath) ?? distro,
    windowsPath,
  );
});

/** Maps a Windows path to the one the backend sees; null when that backend cannot reach it. */
export const toBackendPath = Effect.fn("desktop.localBackends.toBackendPath")(function* (
  instance: Option.Option<DesktopBackendManager.DesktopBackendInstance>,
  path: string,
) {
  if (Option.isNone(instance)) return null;
  const config = yield* instance.value.currentConfig;
  if (Option.isNone(config) || Option.isSome(config.value.preflightFailure)) return null;
  const { runningDistro } = config.value;
  if (runningDistro === undefined) return path;
  const uncDistro = extractDistroFromUncPath(path);
  if (uncDistro !== null && uncDistro.toLowerCase() !== runningDistro.toLowerCase()) return null;
  return Option.getOrNull(yield* windowsPathToWsl(runningDistro, path));
});

/** Where the folder picker opens for a WSL environment: the distro's files, not Windows'. */
export const wslPickFolderDefaultPath = Effect.fn("desktop.localBackends.wslPickFolderDefaultPath")(
  function* (distro: string | null, options: PickFolderOptions | undefined) {
    const wslEnvironment = yield* DesktopWslEnvironment.DesktopWslEnvironment;
    return resolveWslPickFolderDefaultPath(
      options,
      { distro },
      yield* wslEnvironment.listDistros,
      Option.getOrNull(yield* wslEnvironment.getUserHome(distro)),
    );
  },
);
