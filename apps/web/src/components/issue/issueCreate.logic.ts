import type { IssueScopeTarget } from "@devbench/client-runtime/issue-list";
import type {
  IssueAssigneeCandidate,
  IssueCreateInput,
  IssueLabelCandidate,
} from "@devbench/contracts";

/** A scope's identity across renders and environments, for the target picker. */
export function issueCreateTargetKey(target: Pick<IssueScopeTarget, "environmentId" | "input">) {
  return JSON.stringify([
    target.environmentId,
    target.input.tracker,
    target.input.host?.toLowerCase() ?? null,
    target.input.scope.toLowerCase(),
  ]);
}

/** The scope a new issue goes to: the one picked while it is still offered, else the first. */
export function resolveIssueCreateTarget(
  targets: ReadonlyArray<IssueScopeTarget>,
  pickedKey: string | null,
): IssueScopeTarget | null {
  return (
    (pickedKey === null
      ? undefined
      : targets.find((target) => issueCreateTargetKey(target) === pickedKey)) ??
    targets[0] ??
    null
  );
}

/**
 * Null until the issue has a title. Labels are written by name, people by the tracker's own id,
 * and only where the tracker takes them, so a picked set left from another scope is not sent.
 */
export function buildIssueCreateInput(
  target: IssueScopeTarget,
  draft: {
    readonly title: string;
    readonly body: string;
    readonly labels: ReadonlyArray<IssueLabelCandidate>;
    readonly assignees: ReadonlyArray<IssueAssigneeCandidate>;
  },
): IssueCreateInput | null {
  const title = draft.title.trim();
  if (title.length === 0) return null;
  const capabilities = target.tracker.capabilities;
  return {
    ...target.input,
    title,
    body: draft.body.trim().length === 0 ? "" : draft.body,
    labels: capabilities?.labels === true ? draft.labels.map((label) => label.name) : [],
    assignees:
      capabilities?.assignees === true ? draft.assignees.map((assignee) => assignee.id) : [],
  };
}
