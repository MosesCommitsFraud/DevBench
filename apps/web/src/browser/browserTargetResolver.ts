import type {
  BrowserNavigationTarget,
  EnvironmentId,
  PreviewUrlResolution,
} from "@devbench/contracts";
import { isLoopbackHost, normalizePreviewUrl } from "@devbench/shared/preview";
import { isLocalLoopbackHost, isPrivateNetworkHost } from "@devbench/shared/hostClassification";

import { readPreparedConnection } from "~/state/session";

export { normalizeHostname, isLocalLoopbackHost } from "@devbench/shared/hostClassification";

const readEnvironmentUrl = (environmentId: EnvironmentId): URL => {
  const connection = readPreparedConnection(environmentId);
  if (!connection) throw new Error(`Environment ${environmentId} is not connected.`);
  return new URL(connection.httpBaseUrl);
};

const resolveEnvironmentPortTarget = (
  environmentId: EnvironmentId,
  target: Extract<BrowserNavigationTarget, { readonly kind: "environment-port" }>,
  environmentUrl: URL,
  requestedUrl?: string,
  sourceUrl?: URL,
): PreviewUrlResolution => {
  if (!isPrivateNetworkHost(environmentUrl.hostname)) {
    throw new Error(
      "This environment port needs the planned authenticated preview gateway; its server address is not directly private-network reachable.",
    );
  }
  const protocol = target.protocol ?? "http";
  const path = target.path?.startsWith("/") ? target.path : `/${target.path ?? ""}`;
  const normalizedEnvironmentHost = environmentUrl.hostname.replace(/^\[|\]$/g, "");
  // Keep explicit loopback hosts on web; fall back to localhost so Chromium reaches IPv4 or IPv6.
  const resolvedHost = isLocalLoopbackHost(normalizedEnvironmentHost)
    ? sourceUrl && isLocalLoopbackHost(sourceUrl.hostname)
      ? sourceUrl.hostname
      : "localhost"
    : normalizedEnvironmentHost.includes(":")
      ? `[${normalizedEnvironmentHost}]`
      : normalizedEnvironmentHost;
  const resolved = sourceUrl
    ? new URL(sourceUrl)
    : new URL(path, `${protocol}://${resolvedHost}:${target.port}`);
  if (sourceUrl) {
    resolved.hostname = resolvedHost;
    resolved.port = String(target.port);
  }
  return {
    requestedUrl: requestedUrl ?? `${protocol}://localhost:${target.port}${path}`,
    resolvedUrl: resolved.toString(),
    resolutionKind: isLocalLoopbackHost(normalizedEnvironmentHost)
      ? "direct"
      : "direct-private-network",
    environmentId,
  };
};

const resolveLoopbackUrlOrThrow = (environmentId: EnvironmentId, rawUrl: string): string => {
  const normalizedUrl = normalizePreviewUrl(rawUrl);
  const parsed = new URL(normalizedUrl);
  if (!isLoopbackHost(parsed.hostname)) return normalizedUrl;
  return resolveEnvironmentPortTarget(
    environmentId,
    {
      kind: "environment-port",
      port: Number(parsed.port || (parsed.protocol === "https:" ? 443 : 80)),
      protocol: parsed.protocol === "https:" ? "https" : "http",
      path: `${parsed.pathname}${parsed.search}${parsed.hash}`,
    },
    readEnvironmentUrl(environmentId),
    rawUrl,
    parsed,
  ).resolvedUrl;
};

const resolveLoopbackUrl = (environmentId: EnvironmentId, rawUrl: string): string => {
  try {
    return resolveLoopbackUrlOrThrow(environmentId, rawUrl);
  } catch {
    return rawUrl;
  }
};

/** The URL an in-app tab loads: an environment's localhost becomes its own address. */
export const resolveDiscoveredServerUrl = (environmentId: EnvironmentId, rawUrl: string): string =>
  resolveLoopbackUrl(environmentId, rawUrl);

/** The URL for the system browser, which needs an address it can reach itself. */
export const resolveExternalServerUrl = (environmentId: EnvironmentId, rawUrl: string): string =>
  resolveLoopbackUrl(environmentId, rawUrl);

/** Like `resolveExternalServerUrl`, but throws when this machine has no route to the environment's loopback. */
export const resolveReachableExternalServerUrl = (
  environmentId: EnvironmentId,
  rawUrl: string,
): string => resolveLoopbackUrlOrThrow(environmentId, rawUrl);
