import { scopeThreadRef } from "@devbench/client-runtime/environment";
import type { EnvironmentThreadShell } from "@devbench/client-runtime/state/models";
import type { EnvironmentThreadSearchMatch } from "@devbench/client-runtime/state/thread-search";
import { resolveSettledThreadTimestamp } from "@devbench/client-runtime/state/thread-sort";
import { Link } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { ArchiveIcon, GitBranchIcon, Trash2Icon, Undo2Icon } from "lucide-react";

import { cn } from "~/lib/utils";
import { buildThreadRouteParams } from "../../threadRoutes";
import { ProjectFavicon, type ProjectFaviconProject } from "../ProjectFavicon";
import { PullRequestGlyph } from "../pullRequest/pullRequestIcons";
import { PULL_REQUEST_ROW_CLASS, PullRequestRowLines } from "../pullRequest/PullRequestListRow";
import { ThreadSearchMatchExcerpt } from "../ThreadSearchMatch";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";

export type SettledThreadAction = "unsettle" | "archive" | "delete";

export function SettledThreadRow(props: {
  thread: EnvironmentThreadShell;
  project: ProjectFaviconProject | null;
  environmentLabel: string | undefined;
  match: EnvironmentThreadSearchMatch | undefined;
  matchQuery: string;
  onOpen: () => void;
  onAction: (action: SettledThreadAction) => void;
}) {
  const gt = useGT();
  const { thread } = props;
  const pullRequest = thread.pullRequests[0];
  const actions = [
    { action: "unsettle", label: gt("Unsettle thread"), Icon: Undo2Icon },
    { action: "archive", label: gt("Archive thread"), Icon: ArchiveIcon },
    { action: "delete", label: gt("Delete thread"), Icon: Trash2Icon },
  ] as const;
  return (
    <div className="group/settled-row relative flex items-center rounded-md [content-visibility:auto] [contain-intrinsic-block-size:56.5px] hover:bg-foreground/6">
      <Link
        to="/$environmentId/$threadId"
        params={buildThreadRouteParams(scopeThreadRef(thread.environmentId, thread.id))}
        onClick={props.onOpen}
        className={cn(PULL_REQUEST_ROW_CLASS, "min-w-0 flex-1 gap-3 px-3 py-2.5")}
      >
        {props.project ? (
          <ProjectFavicon project={props.project} className="size-4 shrink-0" />
        ) : (
          <span className="size-4 shrink-0" />
        )}
        <span className="flex min-w-0 flex-1 flex-col">
          <PullRequestRowLines
            number={null}
            title={thread.title}
            meta={
              <>
                {props.project ? <span className="truncate">{props.project.title}</span> : null}
                {props.environmentLabel ? (
                  <span className="truncate">{props.environmentLabel}</span>
                ) : null}
                {thread.branch ? (
                  <span className="inline-flex min-w-0 items-center gap-1 font-mono">
                    <GitBranchIcon aria-hidden className="size-3 shrink-0" />
                    <span className="truncate">{thread.branch}</span>
                  </span>
                ) : null}
                {pullRequest ? (
                  <span className="inline-flex shrink-0 items-center gap-1 tabular-nums">
                    <PullRequestGlyph.pullRequest aria-hidden className="size-3" />
                    {`#${pullRequest.number}`}
                  </span>
                ) : null}
              </>
            }
            updatedAt={resolveSettledThreadTimestamp(thread)}
          />
          {props.match ? (
            <ThreadSearchMatchExcerpt
              match={{
                source: props.match.source,
                snippet: props.match.snippet,
                query: props.matchQuery,
              }}
            />
          ) : null}
        </span>
      </Link>
      <span className="absolute top-1 right-2 flex rounded-md bg-accent opacity-0 pointer-coarse:static pointer-coarse:mr-2 pointer-coarse:bg-transparent group-hover/settled-row:opacity-100 focus-within:opacity-100 pointer-coarse:opacity-100">
        {actions.map(({ action, label, Icon }) => (
          <SharedTooltipTrigger
            key={action}
            render={
              <Button
                size="icon-xs"
                variant="ghost-muted"
                aria-label={label}
                onClick={() => props.onAction(action)}
              />
            }
            label={label}
          >
            <Icon aria-hidden />
          </SharedTooltipTrigger>
        ))}
      </span>
    </div>
  );
}
