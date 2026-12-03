import { useAtomValue } from "@effect/atom-react";
import { scopedThreadKey } from "@devbench/client-runtime/environment";
import { holdIssuePages, issueCreateScopes } from "@devbench/client-runtime/issue-list";
import { issueTrackerDetailText } from "@devbench/client-runtime/state/issue-trackers";
import { issueEntryKey } from "@devbench/client-runtime/state/issues";
import type {
  EnvironmentId,
  IssueListState,
  ProjectId,
  ScopedThreadRef,
} from "@devbench/contracts";
import { useNavigate } from "@tanstack/react-router";
import { T, useGT, useMessages } from "gt-react";
import { PlusIcon } from "lucide-react";
import { useState } from "react";

import { useLiveRefresh } from "~/hooks/useLiveRefresh";
import { useRightPanelStore, type IssueSurfaceTarget } from "~/rightPanelStore";
import { useProjects } from "~/state/entities";
import { issueEnvironment, useIssueList, type IssueListTarget } from "~/state/issues";
import { useDebouncedValue } from "~/state/queries";

import {
  PROJECT_LIST_PAGE_SIZE,
  ProjectListNote,
  ProjectListPanel,
  useProjectListView,
} from "../ProjectListPanel";
import { PullRequestListGhost } from "../pullRequest/PullRequestGhosts";
import { resolveFilterOptions } from "../pullRequest/pullRequestListOptions";
import { PullRequestsUnavailableState } from "../pullRequest/PullRequestsUnavailableState";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { IssueCreateDialog } from "./IssueCreateDialog";
import { readIssueListPreferences } from "./issueListPreferences";
import { ISSUE_STATE_TABS } from "./issueListOptions";
import { IssueRow } from "./IssueRow";

/** The most rows one issue read may return per scope. */
const MAX_ROWS = 200;
const NO_PAGES: Parameters<typeof holdIssuePages>[1] = new Map();

/** The project's issues beside its chat; a row opens as its own tab. */
export function ProjectIssueListPanel({
  threadRef,
  environmentId,
  projectId,
  visible,
}: {
  threadRef: ScopedThreadRef;
  environmentId: EnvironmentId;
  projectId: ProjectId;
  visible: boolean;
}) {
  const gt = useGT();
  const resolve = useMessages();
  const navigate = useNavigate();
  const projects = useProjects();
  const [view, setView] = useProjectListView(`issues:${scopedThreadKey(threadRef)}:${projectId}`);
  const state = view.state as IssueListState;
  const query = useDebouncedValue(view.query.trim(), 300);
  const targets: ReadonlyArray<IssueListTarget> = [
    {
      environmentId,
      input: { state, projectId, limit: view.limit, ...(query ? { query } : {}) },
    },
  ];
  const list = useIssueList(targets);
  useLiveRefresh(
    () => {
      if (!list.isPending) list.reload();
    },
    { key: JSON.stringify(targets), enabled: visible },
  );
  const answer = list.answers[0]?.[1] ?? null;
  const canCreate = useAtomValue(issueEnvironment.create.permissionAtom(environmentId));
  const createTargets = canCreate
    ? issueCreateScopes(
        holdIssuePages(list.answers, NO_PAGES, JSON.stringify(targets)),
        projects.filter(
          (project) => project.environmentId === environmentId && project.id === projectId,
        ),
      )
    : [];
  const [creating, setCreating] = useState(false);
  // A surface without an environment is the thread's own, as links in the chat open it.
  const openIssue = ({ environmentId: _own, ...target }: IssueSurfaceTarget) =>
    useRightPanelStore.getState().openIssue(threadRef, target);
  const entries = answer?.entries ?? [];
  const unreadable = answer?.trackers.filter((tracker) => !tracker.configured) ?? [];
  const showScope = new Set(entries.map((entry) => entry.scope.toLowerCase())).size > 1;
  const showTracker = new Set(entries.map((entry) => entry.host.toLowerCase())).size > 1;

  return (
    <>
      <ProjectListPanel
        searchLabel={gt("Search issues")}
        query={view.query}
        searching={view.query.trim() !== query || (query !== "" && list.isPending)}
        onQuery={(next) => setView({ ...view, query: next, limit: PROJECT_LIST_PAGE_SIZE })}
        state={state}
        stateOptions={resolveFilterOptions(ISSUE_STATE_TABS, resolve)}
        onState={(next) => setView({ ...view, state: next, limit: PROJECT_LIST_PAGE_SIZE })}
        refreshing={list.isPending}
        onRefresh={list.refresh}
        openPageLabel={gt("Open issues")}
        onOpenPage={() => void navigate({ to: "/issues", search: readIssueListPreferences() })}
        actions={
          createTargets.length > 0 ? (
            <SharedTooltipTrigger
              render={
                <Button
                  size="icon-sm"
                  variant="ghost-muted"
                  aria-label={gt("New issue")}
                  onClick={() => setCreating(true)}
                />
              }
              label={<T>New issue</T>}
            >
              <PlusIcon aria-hidden className="size-4" />
            </SharedTooltipTrigger>
          ) : null
        }
        onLoadMore={
          answer !== null && Object.keys(answer.nextCursors).length > 0 && view.limit < MAX_ROWS
            ? () =>
                setView({ ...view, limit: Math.min(view.limit + PROJECT_LIST_PAGE_SIZE, MAX_ROWS) })
            : undefined
        }
      >
        {answer === null ? (
          list.error ? (
            <PullRequestsUnavailableState
              title={gt("Issues unavailable")}
              error={list.error}
              onRetry={list.retry}
              refreshing={list.isPending}
            />
          ) : (
            <PullRequestListGhost />
          )
        ) : (
          <>
            {list.error ? <ProjectListNote error>{list.error}</ProjectListNote> : null}
            {unreadable.map((tracker) => (
              <ProjectListNote key={`${tracker.tracker}:${tracker.host}`}>
                {tracker.detail === null
                  ? gt("This tracker cannot be read right now.")
                  : issueTrackerDetailText(tracker.detail, resolve)}
              </ProjectListNote>
            ))}
            {answer.errors.map((error) => (
              <ProjectListNote key={error.message} error>
                {error.message}
              </ProjectListNote>
            ))}
            {entries.length === 0 && unreadable.length === 0 && answer.errors.length === 0 ? (
              <ProjectListNote>
                {answer.trackers.length === 0 ? (
                  <T>Add a project whose remote is on a supported tracker.</T>
                ) : query ? (
                  <T>Nothing matches that.</T>
                ) : (
                  <T>No issues under these filters.</T>
                )}
              </ProjectListNote>
            ) : null}
            {entries.map((entry) => (
              <IssueRow
                key={issueEntryKey(entry)}
                entry={{ ...entry, environmentId }}
                selected={false}
                showScope={showScope}
                showTracker={showTracker}
                onSelect={openIssue}
              />
            ))}
          </>
        )}
      </ProjectListPanel>
      <IssueCreateDialog
        open={creating}
        onOpenChange={setCreating}
        targets={createTargets}
        targetsPending={list.isPending}
        onCreated={(target, created) =>
          openIssue({
            projectId: target.input.projectId,
            tracker: target.input.tracker,
            ...(target.input.host === undefined ? {} : { host: target.input.host }),
            scope: target.input.scope,
            key: created.key,
            url: created.url,
          })
        }
      />
    </>
  );
}
