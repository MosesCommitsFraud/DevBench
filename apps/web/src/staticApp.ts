import { getPairingTokenFromUrl } from "@devbench/shared/remote";

function configuredBackendUrl(): string {
  return import.meta.env.VITE_HTTP_URL?.trim() || import.meta.env.VITE_WS_URL?.trim() || "";
}

/**
 * Whether this is a static build of the web app with no server of its own: built with a
 * `VITE_HOSTED_APP_CHANNEL` and no backend URL. It reaches environments only through saved
 * connections.
 */
export function isHostedStaticApp(): boolean {
  if (configuredBackendUrl()) return false;
  const channel = import.meta.env.VITE_HOSTED_APP_CHANNEL?.trim().toLowerCase();
  return channel === "latest" || channel === "nightly";
}

export interface PairingLinkRequest {
  readonly host: string;
  readonly token: string;
  readonly label: string;
}

/** A `/pair?host=…#token=…` link that adds another backend to this browser. */
export function readPairingLinkRequest(
  url: URL = new URL(window.location.href),
): PairingLinkRequest | null {
  const host = url.searchParams.get("host")?.trim() ?? "";
  const token = getPairingTokenFromUrl(url)?.trim() ?? "";
  const label = url.searchParams.get("label")?.trim() ?? "";
  if (!host || !token) return null;
  return { host, token, label };
}
