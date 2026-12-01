import {
  DEVBENCH_PROJECT_FILE_NAME,
  type EnvironmentId,
  type DevBenchProjectFile,
  type DevBenchProjectFileScript,
} from "@devbench/contracts";
import { parseDevBenchProjectFile } from "@devbench/shared/devbenchProjectFile";

import { useProjectFileQuery } from "~/components/files/projectFilesQueryState";

const NO_SCRIPTS: ReadonlyArray<DevBenchProjectFileScript> = [];

export interface DevBenchProjectFileState {
  status: "loading" | "missing" | "invalid" | "valid";
  file: DevBenchProjectFile | null;
  scripts: ReadonlyArray<DevBenchProjectFileScript>;
  refresh: () => void;
}

export function useDevBenchProjectFileState(
  environmentId: EnvironmentId,
  cwd: string | null,
): DevBenchProjectFileState {
  const query = useProjectFileQuery(
    environmentId,
    cwd ?? "",
    DEVBENCH_PROJECT_FILE_NAME,
    cwd !== null,
  );
  const contents = query.data && !query.data.truncated ? query.data.contents : null;
  const isPending = query.isPending;
  const refresh = query.refresh;
  if (contents === null) {
    return {
      status: isPending ? "loading" : "missing",
      file: null,
      scripts: NO_SCRIPTS,
      refresh,
    } as const;
  }
  const file = parseDevBenchProjectFile(contents);
  if (file === null) {
    return { status: "invalid", file: null, scripts: NO_SCRIPTS, refresh } as const;
  }
  return { status: "valid", file, scripts: file.scripts ?? NO_SCRIPTS, refresh } as const;
}
