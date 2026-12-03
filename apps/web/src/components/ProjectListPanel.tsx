import { useAtom } from "@effect/atom-react";
import { Atom } from "effect/reactivity";
import { T, useGT } from "gt-react";
import { Maximize2Icon } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "~/lib/utils";

import { PullRequestCompactFilterMenu } from "./pullRequest/PullRequestCompactFilterMenu";
import {
  PullRequestSearchInput,
  type PullRequestFilterOption,
} from "./pullRequest/PullRequestListFilters";
import { Button } from "./ui/button";
import { RefreshIcon } from "./ui/refresh-icon";
import { SharedTooltipTrigger } from "./ui/shared-tooltip";

export const PROJECT_LIST_PAGE_SIZE = 50;

interface ProjectListView {
  readonly query: string;
  readonly state: string;
  readonly limit: number;
}

// The panel unmounts while another tab is shown, so its filters outlive it here.
const projectListView = Atom.family((_key: string) =>
  Atom.make<ProjectListView>({
    query: "",
    state: "open",
    limit: PROJECT_LIST_PAGE_SIZE,
  }).pipe(Atom.keepAlive),
);

export const useProjectListView = (key: string) => useAtom(projectListView(key));

/** A project's issues or pull requests in the panel beside a chat. */
export function ProjectListPanel<State extends string>({
  searchLabel,
  query,
  searching,
  onQuery,
  state,
  stateOptions,
  onState,
  refreshing,
  onRefresh,
  openPageLabel,
  onOpenPage,
  actions,
  onLoadMore,
  children,
}: {
  searchLabel: string;
  query: string;
  searching: boolean;
  onQuery: (query: string) => void;
  state: State;
  stateOptions: ReadonlyArray<PullRequestFilterOption<State>>;
  onState: (state: State) => void;
  refreshing: boolean;
  onRefresh: () => void;
  openPageLabel: string;
  onOpenPage: () => void;
  actions?: ReactNode;
  /** Absent once everything is shown. */
  onLoadMore?: (() => void) | undefined;
  children: ReactNode;
}) {
  const gt = useGT();
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-1 px-3 py-2">
        <div className="flex min-w-40 flex-1">
          <PullRequestSearchInput
            value={query}
            label={searchLabel}
            placeholder={searchLabel}
            busy={searching}
            onChange={onQuery}
            onSubmit={onQuery}
          />
        </div>
        <PullRequestCompactFilterMenu
          label={gt("Filter by state")}
          value={state}
          options={stateOptions}
          onChange={onState}
        />
        {actions}
        <SharedTooltipTrigger
          render={
            <Button
              size="icon-sm"
              variant="ghost-muted"
              aria-label={gt("Refresh")}
              disabled={refreshing}
              onClick={onRefresh}
            />
          }
          label={<T>Refresh</T>}
        >
          <RefreshIcon size="sm" refreshing={refreshing} />
        </SharedTooltipTrigger>
        <SharedTooltipTrigger
          render={
            <Button
              size="icon-sm"
              variant="ghost-muted"
              aria-label={openPageLabel}
              onClick={onOpenPage}
            />
          }
          label={openPageLabel}
        >
          <Maximize2Icon aria-hidden className="size-3.5" />
        </SharedTooltipTrigger>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-1.5 pb-3 *:shrink-0">
        {children}
        {onLoadMore ? (
          <div className="px-1.5">
            <Button size="sm" variant="ghost-muted" disabled={refreshing} onClick={onLoadMore}>
              {refreshing ? <T>Loading…</T> : <T>Load more</T>}
            </Button>
          </div>
        ) : null}
      </div>
    </div>
  );
}

export function ProjectListNote({
  children,
  error = false,
}: {
  children: ReactNode;
  error?: boolean;
}) {
  return (
    <p
      className={cn(
        "px-3 py-1",
        error ? "text-xs text-destructive" : "text-sm text-muted-foreground",
      )}
    >
      {children}
    </p>
  );
}
