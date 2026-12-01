import { isLoopbackHost } from "@devbench/shared/preview";
import * as NetService from "@devbench/shared/Net";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Ref from "effect/Ref";
import * as Stream from "effect/Stream";

import * as DesktopAppSettings from "./DesktopAppSettings.ts";
import * as DesktopBackendManager from "./DesktopBackendManager.ts";
import * as DesktopBackendRegistry from "./DesktopBackendRegistry.ts";
import * as DesktopServerExposure from "./DesktopServerExposure.ts";
import { scanForWslPort } from "./DesktopWslBackend.ts";
import * as DesktopWslEnvironment from "./DesktopWslEnvironment.ts";
import * as DesktopWslLaunch from "./DesktopWslLaunch.ts";

export interface WslPrimaryFailure {
  readonly reason: string;
  /** The distro cannot run the server at all, so WSL-only mode was turned off. */
  readonly fatal: boolean;
}

const HOME_OWNED =
  "Another DevBench server is using this distro's DevBench home, or an older background service is set up for it. Stop that server or pair with it, or try `devbench update` in the distro.";

/**
 * The primary server of a WSL-only shell, run inside WSL by the desktop host instead of on Windows.
 * The page keeps the shell's own origin; the server takes the next free port after it, as the WSL
 * backend beside a Windows primary does, because mirrored networking shares loopback ports.
 */
export class DesktopWslPrimary extends Context.Service<
  DesktopWslPrimary,
  {
    /** Whether this launch runs its primary in WSL: WSL-only is on and WSL is installed. */
    readonly requested: Effect.Effect<boolean>;
    readonly start: Effect.Effect<void>;
    /** Why the WSL primary stopped trying, until it is ready again. */
    readonly failure: Effect.Effect<Option.Option<WslPrimaryFailure>>;
    /** Fires when it starts, stops, becomes ready or fails. */
    readonly changes: Stream.Stream<void>;
  }
>()("@devbench/desktop-core/DesktopWslPrimary") {}

const make = Effect.gen(function* () {
  const registry = yield* DesktopBackendRegistry.DesktopBackendRegistry;
  const launch = yield* DesktopWslLaunch.DesktopWslLaunch;
  const exposure = yield* DesktopServerExposure.DesktopServerExposure;
  const appSettings = yield* DesktopAppSettings.DesktopAppSettings;
  const wslEnvironment = yield* DesktopWslEnvironment.DesktopWslEnvironment;
  const net = yield* NetService.NetService;
  const changes = yield* PubSub.sliding<void>(1);
  const failure = yield* Ref.make(Option.none<WslPrimaryFailure>());
  const notify = PubSub.publish(changes, undefined).pipe(Effect.asVoid);
  const fail = (next: WslPrimaryFailure) =>
    Ref.set(failure, Option.some(next)).pipe(Effect.andThen(notify));

  const requested = Effect.gen(function* () {
    const settings = yield* appSettings.get;
    return (
      settings.localEnvironmentEnabled &&
      settings.wslOnly &&
      settings.wslBackendEnabled &&
      (yield* wslEnvironment.isAvailable)
    );
  });

  const start = Effect.gen(function* () {
    const settings = yield* appSettings.get;
    const config = yield* exposure.backendConfig;
    const port = yield* scanForWslPort(config.port + 1).pipe(
      Effect.provideService(NetService.NetService, net),
    );
    yield* wslEnvironment.preWarm(settings.wslDistro);
    const instance = yield* registry.register({
      id: DesktopBackendManager.PRIMARY_INSTANCE_ID,
      label: Effect.succeed(settings.wslDistro ? `WSL (${settings.wslDistro})` : "WSL"),
      configResolve: launch.resolve({
        port,
        distro: settings.wslDistro,
        listenWide: !isLoopbackHost(config.bindHost),
      }),
      // A distro that cannot run the server turns WSL-only mode off, as in the Electron shell; the
      // shell then starts its Windows server.
      onPreflightFailed: (preflight) =>
        (preflight.fatal ? appSettings.applyWslWindowsFallback : Effect.void).pipe(
          Effect.ignore({ log: true }),
          Effect.andThen(fail({ reason: preflight.reason, fatal: preflight.fatal })),
          Effect.as(false),
        ),
      onStateDirOwned: () => fail({ reason: HOME_OWNED, fatal: false }),
      onReady: () => Ref.set(failure, Option.none()).pipe(Effect.andThen(notify)),
      onShutdown: () => notify,
    });
    yield* instance.start;
  }).pipe(
    Effect.catch((error) =>
      fail({ reason: `The WSL server could not start: ${error.message}`, fatal: false }),
    ),
  );

  return DesktopWslPrimary.of({
    requested,
    start,
    failure: Ref.get(failure),
    changes: Stream.fromPubSub(changes),
  });
});

export const layer = Layer.effect(DesktopWslPrimary, make);
