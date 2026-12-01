import { useAtomValue } from "@effect/atom-react";
import {
  PREVIEW_STREAM_BASE_PATH,
  previewStreamDownloadUrl,
} from "@devbench/client-runtime/preview/server-browser-stream";
import {
  type DeviceHubAccess,
  resolveDeviceHubAccess,
} from "@devbench/client-runtime/state/deviceHubAccess";
import type { EnvironmentId } from "@devbench/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { environmentSession } from "./session";

const ACCESS_RETRY_INTERVAL_MS = 10_000;

const accessAtom = (environmentId: EnvironmentId, label: string) =>
  connectionAtomRuntime
    .atom((get) => {
      const prepared = Option.getOrNull(
        get(environmentSession.preparedConnectionValueAtom(environmentId)),
      );
      if (prepared === null) return Effect.never;
      return resolveDeviceHubAccess({ prepared, hubBasePath: PREVIEW_STREAM_BASE_PATH });
    })
    .pipe(Atom.setIdleTTL(60_000), Atom.withLabel(`${label}:${environmentId}`));

const previewStreamAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  accessAtom(environmentId, "preview-stream-access"),
);

// A ticket lives a few minutes, and the stream keeps its access while it stays connected, so a
// save or upload asks for its own. A separate atom leaves the connected stream alone.
const transferAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  accessAtom(environmentId, "preview-stream-transfer-access"),
);

// Only a surface the user is looking at retries a failed lookup; one-shot readers such as
// picture-in-picture see the failure at once.
const retryingPreviewStreamAccessAtom = Atom.family((environmentId: EnvironmentId) =>
  Atom.make((get) => {
    const access = previewStreamAccessAtom(environmentId);
    const result = get(access);
    if (AsyncResult.isFailure(result)) {
      const timer = setTimeout(() => get.refresh(access), ACCESS_RETRY_INTERVAL_MS);
      get.addFinalizer(() => clearTimeout(timer));
    }
    return result;
  }),
);

export function usePreviewStreamAccess(
  environmentId: EnvironmentId,
  options?: { readonly retry: boolean },
): DeviceHubAccess | null {
  const result = useAtomValue(
    options?.retry
      ? retryingPreviewStreamAccessAtom(environmentId)
      : previewStreamAccessAtom(environmentId),
  );
  return AsyncResult.isSuccess(result) ? result.value : null;
}

export function refreshPreviewStreamAccess(environmentId: EnvironmentId): void {
  appAtomRegistry.refresh(previewStreamAccessAtom(environmentId));
}

export function readPreviewStreamAccess(
  environmentId: EnvironmentId,
  refresh: boolean,
): Promise<DeviceHubAccess | null> {
  return readAccess(previewStreamAccessAtom(environmentId), refresh);
}

/** Access minted now, for a download or upload that must not carry an expired ticket. */
export function readFreshPreviewStreamAccess(
  environmentId: EnvironmentId,
): Promise<DeviceHubAccess | null> {
  return readAccess(transferAccessAtom(environmentId), true);
}

/** Saves a file the page downloaded; false when no access could be had. */
export async function savePreviewStreamDownload(
  target: {
    readonly environmentId: EnvironmentId;
    readonly threadId: string;
    readonly tabId: string;
  },
  download: { readonly id: string; readonly fileName: string },
): Promise<boolean> {
  const access = await readFreshPreviewStreamAccess(target.environmentId);
  if (access === null) return false;
  const anchor = document.createElement("a");
  anchor.href = previewStreamDownloadUrl(
    { access, threadId: target.threadId, tabId: target.tabId },
    download.id,
  );
  anchor.download = download.fileName;
  anchor.click();
  return true;
}

function readAccess(
  atom: ReturnType<typeof previewStreamAccessAtom>,
  refresh: boolean,
): Promise<DeviceHubAccess | null> {
  if (refresh) appAtomRegistry.refresh(atom);
  return Effect.runPromise(
    AtomRegistry.getResult(appAtomRegistry, atom, { suspendOnWaiting: true }).pipe(
      Effect.timeout("10 seconds"),
      Effect.orElseSucceed(() => null),
    ),
  );
}
