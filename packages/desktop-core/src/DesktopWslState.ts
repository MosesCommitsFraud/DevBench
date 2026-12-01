import type { DesktopWslState } from "@devbench/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";

/** The WSL state the settings page shows; the shell that runs the WSL backend reports its preflight. */
export const readWslState = Effect.fn("desktop.wsl.readState")(function* (
  lastPreflightError: Effect.Effect<Option.Option<string>>,
): Effect.fn.Return<
  DesktopWslState,
  never,
  DesktopAppSettings.DesktopAppSettings | DesktopWslEnvironment.DesktopWslEnvironment
> {
  const appSettings = yield* DesktopAppSettings.DesktopAppSettings;
  const wslEnvironment = yield* DesktopWslEnvironment.DesktopWslEnvironment;
  const settings = yield* appSettings.get;
  const available = settings.localEnvironmentEnabled && (yield* wslEnvironment.isAvailable);
  // Listing distros on non-WSL hosts spawns wsl.exe only to time out.
  const distros = available ? yield* wslEnvironment.listDistros : [];
  const preflightError = yield* lastPreflightError;
  return {
    enabled: settings.wslBackendEnabled,
    distro: settings.wslDistro,
    available,
    wslOnly: settings.wslOnly,
    distros,
    preflightError: settings.wslOnly ? null : Option.getOrNull(preflightError),
  };
});
