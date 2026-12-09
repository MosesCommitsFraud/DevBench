import { scopedThreadKey, scopeThreadRef } from "@devbench/client-runtime/environment";
import { thrownErrorMessage } from "@devbench/client-runtime/errors";
import type { EnvironmentThreadShell } from "@devbench/client-runtime/state/models";
import {
  isAtomCommandInterrupted,
  settlePromise,
  squashAtomCommandFailure,
} from "@devbench/client-runtime/state/runtime";
import {
  filterVisibleThreadListThreads,
  searchThreadList,
} from "@devbench/client-runtime/state/thread-list";
import { threadSearchMatchKey } from "@devbench/client-runtime/state/thread-search";
import { effectiveSnoozed } from "@devbench/client-runtime/state/thread-settled";
import { sortSettledThreads } from "@devbench/client-runtime/state/thread-sort";
import { settledShelfFrontier } from "@devbench/client-runtime/state/threads";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { msg, T, useGT, useMessages } from "gt-react";
import {
  CalendarIcon,
  CircleSlashIcon,
  FolderGit2Icon,
  HistoryIcon,
  LayersIcon,
  MonitorIcon,
} from "lucide-react";
import { useState } from "react";

import { isDesktopApp } from "../../env";
import { useNowMinute } from "../../hooks/useNowMinute";
import { useThreadActions } from "../../hooks/useThreadActions";
import { m } from "../../i18n/messages";
import { workspaceAreaProps } from "../../lib/workspaceFocus";
import {
  useDelegatedUnderParent,
  useProjects,
  useQuietThreadShells,
  useServerConfigs,
} from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import { useOlderSettledShelf, useOlderSettledShelfGrowth } from "../../state/olderSettledShelf";
import { useThreadSearch } from "../../state/queries";
import { findForMessageMatch, openThreadFindOnQuery } from "../chat/threadFindStore";
import { issueFilterProjects } from "../issue/issuesSearch.logic";
import { PullRequestCompactFilterMenu } from "../pullRequest/PullRequestCompactFilterMenu";
import { PullRequestGlyph } from "../pullRequest/pullRequestIcons";
import {
  pullRequestProjectKey,
  PullRequestSearchInput,
} from "../pullRequest/PullRequestListFilters";
import { resolveFilterOptions } from "../pullRequest/pullRequestListOptions";
import { Button } from "../ui/button";
import {
  Empty,
  EmptyContent,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "../ui/empty";
import { SidebarInset } from "../ui/sidebar";
import { Spinner } from "../ui/spinner";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbItem } from "../WorkspaceBreadcrumb";
import { WorkspacePageContainer } from "../WorkspacePageContainer";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import { type SettledThreadAction, SettledThreadRow } from "./SettledThreadRow";
import {
  groupSettledByMonth,
  matchesSettledFilters,
  settledPeriodRange,
  type SettledPeriod,
  type SettledPullRequestFilter,
  type SettledSearch,
} from "./settledThreads.logic";

const PAGE_COUNT = 50;

const PERIODS = [
  { value: "all", label: msg("Any time"), Icon: CalendarIcon },
  { value: "7d", label: msg("Last 7 days"), Icon: CalendarIcon },
  { value: "30d", label: msg("Last 30 days"), Icon: CalendarIcon },
  { value: "90d", label: msg("Last 90 days"), Icon: CalendarIcon },
  { value: "older", label: msg("Older than 90 days"), Icon: CalendarIcon },
] as const;

const PULL_REQUESTS = [
  { value: "all", label: msg("With or without a PR"), Icon: LayersIcon },
  { value: "with", label: msg("With a PR"), Icon: PullRequestGlyph.pullRequest },
  { value: "without", label: msg("Without a PR"), Icon: CircleSlashIcon },
] as const;

const ACTION_FAILED = {
  unsettle: msg("Failed to unsettle thread"),
  archive: msg("Failed to archive thread"),
  delete: msg("Failed to delete thread"),
} as const satisfies Record<SettledThreadAction, string>;

const monthFormat = new Intl.DateTimeFormat(undefined, { month: "long", year: "numeric" });

const NO_FILTERS: SettledSearch = {
  settledQuery: undefined,
  settledProject: undefined,
  settledIn: undefined,
  settledPeriod: undefined,
  settledPr: undefined,
};

/** Every settled thread, searchable by title and message and filterable, newest settle first. */
export function SettledThreadsPage() {
  const gt = useGT();
  const resolve = useMessages();
  const navigate = useNavigate({ from: "/settled" });
  const search = useSearch({ from: "/_chat/settled" });
  const { environments } = useEnvironments();
  const serverConfigs = useServerConfigs();
  const projects = useProjects();
  const threads = useQuietThreadShells();
  const delegatedUnderParent = useDelegatedUnderParent();
  const now = useNowMinute();
  const { unsettleThread, archiveThread, confirmAndDeleteThread } = useThreadActions();

  const query = search.settledQuery ?? "";
  const period: SettledPeriod = search.settledPeriod ?? "all";
  const pullRequest: SettledPullRequestFilter = search.settledPr ?? "all";
  const environmentLabels = new Map(environments.map((e) => [e.environmentId, e.label] as const));
  const severalEnvironments = serverConfigs.size > 1;
  const environmentIds = [...serverConfigs.keys()].filter(
    (id) => search.settledIn === undefined || id === search.settledIn,
  );
  const filterProjects = issueFilterProjects(
    projects.filter((project) => environmentIds.includes(project.environmentId)),
    environmentLabels,
  );
  const selectedProject =
    filterProjects.find((project) => pullRequestProjectKey(project) === search.settledProject) ??
    null;
  const projectByKey = new Map(
    projects.map((project) => [pullRequestProjectKey(project), project] as const),
  );
  const update = (patch: SettledSearch) =>
    void navigate({ search: { ...search, ...patch }, replace: true });

  const filterKey = JSON.stringify([
    search.settledProject,
    search.settledIn,
    search.settledPeriod,
    search.settledPr,
  ]);
  const [page, setPage] = useState({ filterKey, count: PAGE_COUNT });
  const visibleCount = page.filterKey === filterKey ? page.count : PAGE_COUNT;

  const shelf = useOlderSettledShelf({
    scopes: selectedProject
      ? [{ environmentId: selectedProject.environmentId, projectIds: [selectedProject.id] }]
      : environmentIds.map((environmentId) => ({ environmentId, projectIds: null })),
    expanded: true,
    visibleCount,
  });
  const nowMs = Date.parse(now);
  const range = settledPeriodRange(period, nowMs);
  const settled = sortSettledThreads(
    filterVisibleThreadListThreads(threads, {
      scopedProjectKeys: selectedProject
        ? new Set([`${selectedProject.environmentId}:${selectedProject.id}`])
        : null,
      delegatedUnderParent,
    }).filter(
      (thread) =>
        environmentIds.includes(thread.environmentId) &&
        thread.settledOverride === "settled" &&
        !effectiveSnoozed(thread, { now }) &&
        matchesSettledFilters(thread, { range, pullRequest }),
    ),
  );
  const listed = settled.filter(shelf.isListed);
  // Pages arrive newest first, so once they reach past the period nothing left can match.
  const frontier = settledShelfFrontier([...shelf.environments.values()]);
  const complete =
    frontier === null || (range.from !== null && Date.parse(frontier.settledAt) < range.from);
  useOlderSettledShelfGrowth(complete ? { ...shelf, visibleCount: 0 } : shelf, listed);

  const isSearching = query.trim().length > 0;
  const threadSearch = useThreadSearch(
    environmentIds,
    query,
    selectedProject
      ? { projectIdsByEnvironment: { [selectedProject.environmentId]: [selectedProject.id] } }
      : {},
  );
  const matchByKey = new Map(
    threadSearch.matches.map((match) => [threadSearchMatchKey(match), match] as const),
  );
  const found = searchThreadList(settled, query, new Set(matchByKey.keys()), nowMs);
  const contentMatches = new Set(found.contentMatches);
  const shown = isSearching
    ? [...found.titleMatches, ...found.contentMatches]
    : listed.slice(0, visibleCount);
  const hasMore = !isSearching && (listed.length > visibleCount || !complete || shelf.failed);

  const matchOf = (thread: EnvironmentThreadShell) =>
    isSearching && contentMatches.has(thread)
      ? matchByKey.get(
          threadSearchMatchKey({ environmentId: thread.environmentId, threadId: thread.id }),
        )
      : undefined;

  const runAction = async (action: SettledThreadAction, thread: EnvironmentThreadShell) => {
    const ref = scopeThreadRef(thread.environmentId, thread.id);
    const outcome = await settlePromise(async () => {
      switch (action) {
        case "unsettle":
          return unsettleThread(ref);
        case "archive":
          return archiveThread(ref);
        case "delete":
          return confirmAndDeleteThread(ref, thread.title);
      }
    });
    const result = outcome._tag === "Failure" ? outcome : outcome.value;
    if (result._tag !== "Failure" || isAtomCommandInterrupted(result)) return;
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title: m(ACTION_FAILED[action]),
        description:
          thrownErrorMessage(squashAtomCommandFailure(result), m) ?? gt`An error occurred.`,
      }),
    );
  };

  const renderRow = (thread: EnvironmentThreadShell) => {
    const threadKey = scopedThreadKey(scopeThreadRef(thread.environmentId, thread.id));
    const match = matchOf(thread);
    return (
      <SettledThreadRow
        key={threadKey}
        thread={thread}
        project={
          projectByKey.get(
            pullRequestProjectKey({ environmentId: thread.environmentId, id: thread.projectId }),
          ) ?? null
        }
        environmentLabel={
          severalEnvironments ? environmentLabels.get(thread.environmentId) : undefined
        }
        match={match}
        matchQuery={threadSearch.query}
        onOpen={() => {
          if (match) {
            openThreadFindOnQuery(threadKey, findForMessageMatch(match, threadSearch.query));
          }
        }}
        onAction={(action) => void runAction(action, thread)}
      />
    );
  };

  const filtered =
    isSearching ||
    selectedProject !== null ||
    search.settledIn !== undefined ||
    period !== "all" ||
    pullRequest !== "all";
  const loading = isSearching
    ? threadSearch.isPending
    : serverConfigs.size === 0 || shelf.loading || (!complete && !shelf.failed);

  return (
    <SidebarInset
      {...workspaceAreaProps("settled", 1, gt`Settled threads`)}
      className="h-dvh min-h-0 overflow-hidden overscroll-y-none"
    >
      <div className="@container/settled flex min-h-0 min-w-0 flex-1 flex-col overflow-x-hidden bg-background">
        <WorkspacePageHeader desktop={isDesktopApp} className="relative bg-background">
          <WorkspaceBreadcrumb ariaLabel={gt`Settled threads breadcrumb`}>
            <WorkspaceBreadcrumbItem current>
              <h1 className="truncate">
                <T>Settled threads</T>
              </h1>
            </WorkspaceBreadcrumbItem>
          </WorkspaceBreadcrumb>
        </WorkspacePageHeader>
        <div className="topbar-scroll-fade scrollbar-gutter-both min-h-0 flex-1 overflow-y-auto">
          <WorkspacePageContainer width="expanded" className="min-h-full gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <div className="min-w-0 basis-full @3xl/settled:min-w-48 @3xl/settled:flex-1 @3xl/settled:basis-0">
                <PullRequestSearchInput
                  value={query}
                  busy={isSearching && threadSearch.isPending}
                  label={gt`Search settled threads`}
                  placeholder={gt`Search titles and messages`}
                  onChange={(value) => update({ settledQuery: value || undefined })}
                  onSubmit={(value) => update({ settledQuery: value || undefined })}
                />
              </div>
              <PullRequestCompactFilterMenu
                label={gt`Filter by project`}
                outlined
                className="max-w-56"
                value={selectedProject ? pullRequestProjectKey(selectedProject) : ""}
                options={[
                  { value: "", label: gt`All projects`, Icon: FolderGit2Icon },
                  ...filterProjects.map((project) => ({
                    value: pullRequestProjectKey(project),
                    label: project.title,
                    Icon: FolderGit2Icon,
                    project,
                  })),
                ]}
                onChange={(value) => update({ settledProject: value || undefined })}
              />
              <PullRequestCompactFilterMenu
                label={gt`Filter by time settled`}
                outlined
                value={period}
                options={resolveFilterOptions(PERIODS, resolve)}
                onChange={(value) => update({ settledPeriod: value === "all" ? undefined : value })}
              />
              <PullRequestCompactFilterMenu
                label={gt`Filter by pull request`}
                outlined
                value={pullRequest}
                options={resolveFilterOptions(PULL_REQUESTS, resolve)}
                onChange={(value) => update({ settledPr: value === "all" ? undefined : value })}
              />
              {severalEnvironments ? (
                <PullRequestCompactFilterMenu
                  label={gt`Filter by machine`}
                  outlined
                  className="max-w-56"
                  value={search.settledIn ?? ""}
                  options={[
                    { value: "", label: gt`All machines`, Icon: MonitorIcon },
                    ...[...serverConfigs.keys()].map((id) => ({
                      value: id as string,
                      label: environmentLabels.get(id) ?? id,
                      Icon: MonitorIcon,
                    })),
                  ]}
                  onChange={(value) =>
                    update({ settledIn: value || undefined, settledProject: undefined })
                  }
                />
              ) : null}
            </div>
            {shown.length === 0 && loading ? (
              <div className="flex justify-center py-12">
                <Spinner tone="muted" />
              </div>
            ) : isSearching && threadSearch.failed ? (
              <p className="px-3 text-xs text-destructive">
                <T>The messages could not be searched.</T>
              </p>
            ) : null}
            {shown.length === 0 && !loading && !hasMore ? (
              <Empty>
                <EmptyMedia variant="icon">
                  <HistoryIcon />
                </EmptyMedia>
                <EmptyHeader>
                  <EmptyTitle>
                    {filtered ? gt`No matching threads` : gt`No settled threads`}
                  </EmptyTitle>
                  {filtered ? null : (
                    <EmptyDescription>
                      <T>Threads you settle show up here.</T>
                    </EmptyDescription>
                  )}
                </EmptyHeader>
                {filtered ? (
                  <EmptyContent>
                    <Button variant="outline" onClick={() => update(NO_FILTERS)}>
                      <T>Clear filters</T>
                    </Button>
                  </EmptyContent>
                ) : null}
              </Empty>
            ) : isSearching ? (
              <div className="flex flex-col gap-1">{shown.map(renderRow)}</div>
            ) : (
              groupSettledByMonth(shown).map((group) => (
                <section key={group.key} className="flex flex-col gap-1">
                  <h2 className="px-3 text-xs font-medium text-muted-foreground">
                    {monthFormat.format(group.date)}
                  </h2>
                  {group.threads.map(renderRow)}
                </section>
              ))
            )}
            {hasMore && !(shown.length === 0 && loading) ? (
              <Button
                size="sm"
                variant="ghost-muted"
                className="self-start"
                disabled={shelf.loading}
                onClick={() => {
                  shelf.retry();
                  setPage({ filterKey, count: visibleCount + PAGE_COUNT });
                }}
              >
                {shelf.loading
                  ? gt`Loading`
                  : shelf.failed
                    ? gt`Could not load older threads. Retry`
                    : gt`Show more`}
              </Button>
            ) : null}
          </WorkspacePageContainer>
        </div>
      </div>
    </SidebarInset>
  );
}
