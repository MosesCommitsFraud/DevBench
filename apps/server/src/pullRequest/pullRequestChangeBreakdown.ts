import type { PullRequestChangeBreakdown } from "@devbench/contracts";
import { summarizeChangedFiles } from "@devbench/shared/changedFileKind";
import type { ProviderFileStats } from "@devbench/source-control-core/server/PullRequestProvider";

export function toChangeBreakdown(stats: ProviderFileStats): PullRequestChangeBreakdown {
  if (stats.truncated) return null;
  return summarizeChangedFiles(stats.files);
}
