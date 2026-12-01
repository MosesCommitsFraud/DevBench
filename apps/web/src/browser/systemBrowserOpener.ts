import type { EnvironmentId } from "@devbench/contracts";
import { isLoopbackHost } from "@devbench/shared/preview";
import { msg } from "gt-react";

import { m } from "~/i18n/messages";
import { readLocalApi } from "~/localApi";

import { resolveReachableExternalServerUrl } from "./browserTargetResolver";

/** The port of an http(s) URL on localhost, 127.0.0.1 or ::1; null for any other URL. */
export function loopbackWebPort(url: string): number | null {
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    if (!isLoopbackHost(parsed.hostname)) return null;
    return Number(parsed.port || (parsed.protocol === "https:" ? 443 : 80));
  } catch {
    return null;
  }
}

/**
 * Opens a URL from an environment's output in the system browser. That browser reaches another
 * machine's loopback only through the environment's private address, so those URLs open through
 * it or not at all.
 */
export function systemBrowserOpener(
  environmentId: EnvironmentId | null,
): (url: string) => Promise<void> {
  return async (url) => {
    const api = readLocalApi();
    if (!api) throw new Error(m(msg("Link opening is unavailable.")));
    const port = loopbackWebPort(url);
    if (environmentId === null || port === null) {
      await api.shell.openExternal(url);
      return;
    }
    let reachable: string;
    try {
      reachable = resolveReachableExternalServerUrl(environmentId, url);
    } catch {
      throw new Error(
        m(
          msg(
            "localhost:{port} runs on another machine, and port forwarding isn't available for it right now.",
            { port },
          ),
        ),
      );
    }
    await api.shell.openExternal(reachable);
  };
}
