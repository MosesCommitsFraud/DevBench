import type { EnvironmentId, PreviewRuntime } from "@devbench/contracts";

import {
  readEnvironmentSupportsServerBrowser,
  useEnvironmentSupportsServerBrowser,
} from "~/state/entities";

/** Browser tabs stream from the environment's server browser, in every client. */
export function previewRuntimeFor(environmentId: EnvironmentId): PreviewRuntime | undefined {
  return readEnvironmentSupportsServerBrowser(environmentId) ? "server" : undefined;
}

export function isPreviewAvailableFor(environmentId: EnvironmentId): boolean {
  return readEnvironmentSupportsServerBrowser(environmentId);
}

export function usePreviewAvailable(environmentId: EnvironmentId | null): boolean {
  return useEnvironmentSupportsServerBrowser(environmentId);
}
