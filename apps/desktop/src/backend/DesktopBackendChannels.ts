import * as DesktopBackendManager from "@devbench/desktop-core/DesktopBackendManager";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as DesktopHostPublisher from "../hostChannel/DesktopHostPublisher.ts";
import * as DesktopBrowserHost from "../preview/DesktopBrowserHost.ts";

/** Host events, the control channel and the embedded browser for backends started over fd 3. */
export const layer = Layer.effect(
  DesktopBackendManager.DesktopBackendChannels,
  Effect.gen(function* () {
    const publisher = yield* DesktopHostPublisher.DesktopHostPublisher;
    const browserHost = yield* DesktopBrowserHost.DesktopBrowserHost;
    return DesktopBackendManager.DesktopBackendChannels.of({
      hostStream: publisher.encoded,
      browserStream: browserHost.events,
      onBrowserCommand: browserHost.handleCommandLine,
      handleControl: publisher.handleControlForSource,
      removeControlSource: publisher.removeControlSource,
    });
  }),
);
