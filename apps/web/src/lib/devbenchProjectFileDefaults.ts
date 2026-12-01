import {
  DEVBENCH_PROJECT_FILE_NAME,
  type EnvironmentId,
  type ProjectReadFileResult,
  type DevBenchProjectFile,
} from "@devbench/contracts";
import { parseDevBenchProjectFile } from "@devbench/shared/devbenchProjectFile";
import { executeAtomQuery } from "@devbench/client-runtime/state/runtime";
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

export async function readDevBenchProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
  signal?: AbortSignal,
): Promise<DevBenchProjectFile | null> {
  const result = await executeAtomQuery(
    appAtomRegistry,
    getProjectFileQueryAtom(environmentId, workspaceRoot, DEVBENCH_PROJECT_FILE_NAME),
    { reportDefect: false, reportFailure: false, signal },
  );
  return toDevBenchProjectFile(
    environmentId,
    workspaceRoot,
    result._tag === "Success" ? result.value : null,
  );
}

/** The project's devbench.json from an earlier read, or `undefined` when none has loaded yet. */
export function peekDevBenchProjectFile(
  environmentId: EnvironmentId,
  workspaceRoot: string,
): DevBenchProjectFile | null | undefined {
  const result = appAtomRegistry.get(
    getProjectFileQueryAtom(environmentId, workspaceRoot, DEVBENCH_PROJECT_FILE_NAME),
  );
  return AsyncResult.isSuccess(result)
    ? toDevBenchProjectFile(environmentId, workspaceRoot, result.value)
    : undefined;
}
