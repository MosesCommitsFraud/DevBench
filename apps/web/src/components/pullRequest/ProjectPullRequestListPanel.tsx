import { scopedThreadKey } from "@devbench/client-runtime/environment";
import type {
  EnvironmentId,
  ProjectId,
  PullRequestAction,
  PullRequestListState,
  ScopedThreadRef,
} from "@devbench/contracts";
import { useNavigate } from "@tanstack/react-router";
import { T, useGT, useMessages } from "gt-react";

import { useLiveRefresh } from "~/hooks/useLiveRefresh";
import { useRightPanelStore } from "~/rightPanelStore";
import { usePullRequestList } from "~/state/pullRequests";
import { useDebouncedValue } from "~/state/queries";

import {
  PROJECT_LIST_PAGE_SIZE,
  ProjectListNote,
  ProjectListPanel,
  useProjectListView,
} from "../ProjectListPanel";
import { PullRequestListGhost } from "./PullRequestGhosts";
import { matchesPullRequestQuery, pullRequestEntryKey } from "./pullRequestList.logic";
import { readPullRequestListPreferences } from "./pullRequestListPreferences";
import { resolveFilterOptions, STATE_TABS } from "./pullRequestListOptions";
import { PullRequestRow } from "./PullRequestRow";
import { PullRequestsUnavailableState } from "./PullRequestsUnavailableState";

/** The most rows one pull request read may return. */
const MAX_ROWS = 500;
/** Rows here only open; merging and closing are in the pull request's own tab. */
const NO_ACTIONS: ReadonlySet<PullRequestAction> = new Set();
const ignoreActed = () => undefined;

/** The project's pull requests beside its chat; a row opens as its own tab. */
export function ProjectPullRequestListPanel({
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
  const [view, setView] = useProjectListView(
    `pull-requests:${scopedThreadKey(threadRef)}:${projectId}`,
  );
  const state = view.state as PullRequestListState;
  const query = useDebouncedValue(view.query.trim(), 300);
  const targets = [
    {
      environmentId,
      input: { state, projectId, limit: view.limit, ...(query ? { query } : {}) },
    },
  ];
  const list = usePullRequestList(targets);
  useLiveRefresh(
    () => {
      if (!list.isPending) list.refresh();
    },
    { key: JSON.stringify(targets), enabled: visible },
  );
  const data = list.data;
  const entries = (data?.entries ?? []).filter(
    (entry) =>
      query === "" ||
      data?.providers.find((provider) => provider.host === entry.host)?.searchesOnHost === true ||
      matchesPullRequestQuery(entry, query),
  );
  const errors = data?.errors ?? [];

  return (
    <ProjectListPanel
      searchLabel={gt("Search pull requests")}
      query={view.query}
      searching={view.query.trim() !== query || (query !== "" && list.isPending)}
      onQuery={(next) => setView({ ...view, query: next, limit: PROJECT_LIST_PAGE_SIZE })}
      state={state}
      stateOptions={resolveFilterOptions(STATE_TABS, resolve)}
      onState={(next) => setView({ ...view, state: next, limit: PROJECT_LIST_PAGE_SIZE })}
      refreshing={list.isPending}
      onRefresh={list.refresh}
      openPageLabel={gt("Open pull requests")}
      onOpenPage={() =>
        void navigate({ to: "/pull-requests", search: readPullRequestListPreferences() })
      }
      onLoadMore={
        data?.truncated && view.limit < MAX_ROWS
          ? () =>
              setView({ ...view, limit: Math.min(view.limit + PROJECT_LIST_PAGE_SIZE, MAX_ROWS) })
          : undefined
      }
    >
      {data === null ? (
        list.error ? (
          <PullRequestsUnavailableState
            error={list.error.message}
            onRetry={list.retry}
            refreshing={list.isPending}
          />
        ) : (
          <PullRequestListGhost />
        )
      ) : (
        <>
          {list.error ? <ProjectListNote error>{list.error.message}</ProjectListNote> : null}
          {errors.map((error) => (
            <ProjectListNote key={error.message} error>
              {error.message}
            </ProjectListNote>
          ))}
          {entries.length === 0 && errors.length === 0 ? (
            <ProjectListNote>
              {data.providers.length === 0 ? (
                <T>Pull requests are not available for this project.</T>
              ) : query ? (
                <T>Nothing matches that.</T>
              ) : (
                <T>No pull requests under these filters.</T>
              )}
            </ProjectListNote>
          ) : null}
          {entries.map((entry) => (
            <PullRequestRow
              key={pullRequestEntryKey(entry)}
              entry={entry}
              selected={false}
              showProjectTitle={false}
              showProvider={false}
              // A surface without an environment is the thread's own.
              onSelect={({ environmentId: _own, ...target }) =>
                useRightPanelStore.getState().openPullRequest(threadRef, target)
              }
              hostActions={NO_ACTIONS}
              onActed={ignoreActed}
            />
          ))}
        </>
      )}
    </ProjectListPanel>
  );
}
