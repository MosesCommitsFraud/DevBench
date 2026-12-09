import {
  DEVBENCH_PROJECT_FILE_NAME,
  type EnvironmentId,
  type ProjectReadFileResult,
  type DevBenchProjectFile,
} from "@devbench/contracts";
import { parseDevBenchProjectFile } from "@devbench/shared/devbenchProjectFile";
import { executeAtomQuery } from "@devbench/client-runtime/state/runtime";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";

import {
  getProjectFileQueryAtom,
  resolveProjectFileQueryData,
} from "~/components/files/projectFilesQueryState";
import { appAtomRegistry } from "~/rpc/atomRegistry";

function toDevBenchProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
  result: ProjectReadFileResult | null,
): DevBenchProjectFile | null {
  const data = resolveProjectFileQueryData(
    environmentId,
    workspaceRoot,
    DEVBENCH_PROJECT_FILE_NAME,
    result,
  );
  if (data === null || data.exists === false || data.truncated) return null;
  return parseDevBenchProjectFile(data.contents);
}

// Matches the destination read bound used when a draft changes project or machine.
const REFRESH_WAIT_MS = 5_000;

export async function readDevBenchProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
  signal?: AbortSignal,
): Promise<DevBenchProjectFile | null> {
  const query = getProjectFileQueryAtom(environmentId, workspaceRoot, DEVBENCH_PROJECT_FILE_NAME);
  // A refresh that fails, or stalls on a reconnecting host, keeps the last file read.
  const lastRead = Option.getOrNull(AsyncResult.value(appAtomRegistry.get(query)));
  const refreshWait = AbortSignal.timeout(REFRESH_WAIT_MS);
  const result = await executeAtomQuery(appAtomRegistry, query, {
    reportDefect: false,
    reportFailure: false,
    signal:
      lastRead === null ? signal : AbortSignal.any(signal ? [signal, refreshWait] : [refreshWait]),
  });
  return toDevBenchProjectFile(
    environmentId,
    workspaceRoot,
    result._tag === "Success" ? result.value : lastRead,
  );
}

/** The project's settled devbench.json, or `undefined` while none has loaded or a refresh is in flight. */
export function peekDevBenchProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
): DevBenchProjectFile | null | undefined {
  const result = appAtomRegistry.get(
    getProjectFileQueryAtom(environmentId, workspaceRoot, DEVBENCH_PROJECT_FILE_NAME),
  );
  return AsyncResult.isSuccess(result) && !result.waiting
    ? toDevBenchProjectFile(environmentId, workspaceRoot, result.value)
    : undefined;
}
