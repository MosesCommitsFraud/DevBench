import { sourceControlClients } from "@devbench/client-runtime/source-control-clients";
import { squashAtomCommandFailure } from "@devbench/client-runtime/state/runtime";
import type {
  EnvironmentId,
  PullRequestCheck,
  PullRequestCheckLog,
  PullRequestDetailView,
  PullRequestRef,
  ScopedThreadRef,
} from "@devbench/contracts";
import { useAtomValue } from "@effect/atom-react";
import { ExternalLinkIcon, HammerIcon, RotateCwIcon } from "lucide-react";
import { msg, T, useGT, useMessages, Var } from "gt-react";
import { useState } from "react";

import { useOpenLink } from "~/browser/useOpenLink";
import { m } from "~/i18n/messages";
import { cn } from "~/lib/utils";
import { pullRequestEnvironment } from "~/state/pullRequests";
import { useEnvironmentQuery } from "~/state/query";
import { useAtomCommand } from "~/state/use-atom-command";

import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { toastManager } from "../ui/toast";
import {
  checkLogExcerptRanges,
  checkLogExcerptText,
  checkLogFailingStep,
  checkLogLines,
  checkLogLocations,
  isCheckLogFailureLine,
  orderPullRequestChecks,
  pullRequestCheckHasLog,
  selectPullRequestCheck,
  type CheckLogLocation,
  type CheckLogRange,
} from "./pullRequestCheckLog.logic";
import {
  pullRequestCheckSelectionKey,
  usePullRequestCheckSelection,
} from "./pullRequestCheckSelection";
import {
  pullRequestFindingKey,
  readableFailure,
  type PullRequestFinding,
} from "./pullRequestDetail.logic";
import { openOnHostLabel } from "./pullRequestLinkContextMenu";
import { PullRequestCheckStatusIcon, pullRequestCheckStatusLabel } from "./pullRequestPresentation";

const LOG_LINES = 1000;

const isFailing = (check: PullRequestCheck) =>
  check.status === "failure" || check.status === "cancelled";

type OpenLocation = (path: string, line?: number) => void;

/** Every check of the head, and the log and annotations of the one picked. */
export function PullRequestChecksTab({
  scrollerRef,
  environmentId,
  threadRef,
  reference,
  detail,
  checksStale,
  pendingFinding,
  fixCheckLabel,
  onFixFinding,
  onOpenLocation,
  onRefreshChecks,
}: {
  scrollerRef: (node: HTMLDivElement | null) => void;
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef | null;
  reference: PullRequestRef;
  detail: PullRequestDetailView;
  checksStale: boolean;
  pendingFinding: string | null;
  fixCheckLabel: string;
  onFixFinding?: ((finding: PullRequestFinding) => void) | undefined;
  /** Shows a file of the change at a line; absent where the host serves no diff. */
  onOpenLocation?: OpenLocation | undefined;
  onRefreshChecks: () => void;
}) {
  const resolve = useMessages();
  const requested = usePullRequestCheckSelection(
    (state) => state.byPullRequest[pullRequestCheckSelectionKey(detail.url)] ?? null,
  );
  const select = usePullRequestCheckSelection((state) => state.select);
  const ordered = orderPullRequestChecks(detail.checks);
  const selected = selectPullRequestCheck(ordered, requested);

  return (
    <div
      ref={scrollerRef}
      tabIndex={-1}
      data-workspace-focus-default
      className="scrollbar-gutter-both h-full overflow-y-auto pb-24 outline-none"
    >
      {checksStale ? (
        <div className="flex items-center gap-2 px-4 pt-3 text-xs text-muted-foreground">
          <span>
            <T>Check details are out of date.</T>
          </span>
          <Button size="xs" variant="ghost" onClick={onRefreshChecks}>
            <T context="verb, button">Refresh</T>
          </Button>
        </div>
      ) : null}
      {ordered.length === 0 ? (
        <p className="px-4 py-3 text-xs text-muted-foreground">
          <T>No checks reported.</T>
        </p>
      ) : (
        <ul
          aria-label={resolve(msg("Checks", { $context: "CI checks section" }))}
          className="flex flex-col px-2 pt-2"
        >
          {ordered.map((check, index) => (
            /* oxlint-disable-next-line react/no-array-index-key -- Check names can repeat across reruns; rows hold no state. */
            <li key={`${index}:${check.name}:${check.url ?? ""}`}>
              <button
                type="button"
                aria-current={check === selected ? "true" : undefined}
                onClick={() => select(detail.url, check.name)}
                className={cn(
                  "flex w-full min-w-0 cursor-pointer items-start gap-2 rounded-md px-2 py-1.5 text-left text-xs leading-5 hover:bg-foreground/6 [&>svg]:mt-0.75",
                  check === selected && "bg-foreground/10",
                )}
              >
                <PullRequestCheckStatusIcon status={check.status} />
                <span className="min-w-0 flex-1 wrap-anywhere">{check.name}</span>
                <span className="shrink-0 text-muted-foreground">
                  {pullRequestCheckStatusLabel(check, resolve)}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {selected === null ? (
        ordered.length > 0 ? (
          <p className="px-4 py-3 text-xs text-muted-foreground">
            <T>No check failed. Pick one to read its log.</T>
          </p>
        ) : null
      ) : (
        <PullRequestCheckDetail
          key={`${selected.name}:${selected.url ?? ""}`}
          environmentId={environmentId}
          threadRef={threadRef}
          reference={reference}
          detail={detail}
          check={selected}
          pendingFinding={pendingFinding}
          fixCheckLabel={fixCheckLabel}
          onFixFinding={onFixFinding}
          onOpenLocation={onOpenLocation}
        />
      )}
    </div>
  );
}

function PullRequestCheckDetail({
  environmentId,
  threadRef,
  reference,
  detail,
  check,
  pendingFinding,
  fixCheckLabel,
  onFixFinding,
  onOpenLocation,
}: {
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef | null;
  reference: PullRequestRef;
  detail: PullRequestDetailView;
  check: PullRequestCheck;
  pendingFinding: string | null;
  fixCheckLabel: string;
  onFixFinding?: ((finding: PullRequestFinding) => void) | undefined;
  onOpenLocation?: OpenLocation | undefined;
}) {
  const gt = useGT();
  const resolve = useMessages();
  const openLink = useOpenLink(threadRef);
  const hasLog = pullRequestCheckHasLog(check);
  const logQuery = useEnvironmentQuery(
    hasLog
      ? pullRequestEnvironment.checkLog({
          environmentId,
          input: {
            projectId: reference.projectId,
            ...(reference.host === undefined ? {} : { host: reference.host }),
            ...(reference.expectedAccountId === undefined
              ? {}
              : { expectedAccountId: reference.expectedAccountId }),
            repository: reference.repository,
            number: reference.number,
            check: check.name,
            tailLines: LOG_LINES,
          },
        })
      : null,
    resolve,
  );
  const canRerun = useAtomValue(pullRequestEnvironment.rerunChecks.permissionAtom(environmentId));
  const rerun = useAtomCommand(pullRequestEnvironment.rerunChecks, { reportFailure: false });
  const [rerunning, setRerunning] = useState(false);
  const log = logQuery.data;
  const lines = log?.log == null ? [] : checkLogLines(log.log);
  const ranges = checkLogExcerptRanges(lines);
  const failing = isFailing(check);
  const failedStep = failing ? checkLogFailingStep(lines) : null;
  const finding: PullRequestFinding = {
    kind: "check",
    check,
    ...(log === null
      ? {}
      : {
          log: {
            excerpt: checkLogExcerptText(lines, ranges),
            annotations: log.annotations ?? [],
          },
        }),
  };
  const findingKey = pullRequestFindingKey(finding);

  const rerunCheck = async () => {
    if (rerunning) return;
    setRerunning(true);
    const result = await rerun({
      environmentId,
      input: {
        projectId: reference.projectId,
        ...(reference.host === undefined ? {} : { host: reference.host }),
        repository: reference.repository,
        number: reference.number,
        check: check.name,
      },
    });
    setRerunning(false);
    if (result._tag === "Failure") {
      toastManager.add({
        type: "error",
        title: m(msg("Could not re-run the check")),
        description: readableFailure(
          squashAtomCommandFailure(result),
          m(msg("The host refused it.")),
        ),
      });
      return;
    }
    const refused = result.value.find((entry) => !entry.rerun);
    toastManager.add(
      refused === undefined
        ? { type: "success", title: m(msg("Re-running the check")) }
        : {
            type: "error",
            title: m(msg("Could not re-run the check")),
            ...(refused.detail === null ? {} : { description: refused.detail }),
          },
    );
  };

  return (
    <section aria-label={check.name} className="mt-2 border-t border-border/60 px-4 pt-3">
      <div className="flex min-w-0 items-start gap-2">
        <PullRequestCheckStatusIcon status={check.status} />
        <div className="min-w-0 flex-1">
          <h3 className="text-sm font-medium wrap-anywhere">{check.name}</h3>
          <p className="text-xs text-muted-foreground">
            {check.description
              ? `${pullRequestCheckStatusLabel(check, resolve)} · ${check.description}`
              : pullRequestCheckStatusLabel(check, resolve)}
          </p>
          {failedStep === null ? null : (
            <p className="text-xs text-muted-foreground wrap-anywhere">
              <T>
                Failed in{" "}
                <Var>
                  <span className="font-mono text-foreground">{failedStep}</span>
                </Var>
              </T>
            </p>
          )}
        </div>
      </div>
      <div className="mt-2 flex flex-wrap items-center gap-1">
        {onFixFinding && failing ? (
          <Button
            size="xs"
            variant="outline"
            disabled={pendingFinding !== null || (hasLog && logQuery.isPending && log === null)}
            onClick={() => onFixFinding(finding)}
          >
            <HammerIcon aria-hidden className="size-3" />
            {pendingFinding === findingKey ? gt("Preparing...") : fixCheckLabel}
          </Button>
        ) : null}
        {canRerun && failing && check.url !== null ? (
          <Button size="xs" variant="ghost" disabled={rerunning} onClick={() => void rerunCheck()}>
            {rerunning ? (
              <Spinner size="sm" aria-hidden />
            ) : (
              <RotateCwIcon aria-hidden className="size-3" />
            )}
            <T context="verb, runs a CI check again">Re-run</T>
          </Button>
        ) : null}
        {check.url === null ? null : (
          <Button
            size="xs"
            variant="ghost-muted"
            onClick={() => {
              if (!check.url) return;
              void openLink(check.url).catch((error: unknown) => {
                console.error(error);
                toastManager.add({ type: "error", title: m(msg("Unable to open check details")) });
              });
            }}
          >
            <ExternalLinkIcon aria-hidden className="size-3" />
            {openOnHostLabel(sourceControlClients.get(detail.provider), resolve)}
          </Button>
        )}
      </div>
      {!hasLog ? (
        <p className="mt-3 text-xs text-muted-foreground">
          {check.status === "pending" ? (
            <T>The log is read once the check finishes.</T>
          ) : (
            <T>The host keeps no log for this check.</T>
          )}
        </p>
      ) : log === null ? (
        logQuery.error !== null && !logQuery.isPending ? (
          <div className="mt-3 flex items-center gap-2 text-xs">
            <span className="text-destructive">{logQuery.error}</span>
            <Button size="xs" variant="ghost" onClick={logQuery.refresh}>
              <T>Retry</T>
            </Button>
          </div>
        ) : (
          <p className="mt-3 flex items-center gap-2 text-xs text-muted-foreground">
            <Spinner size="sm" aria-hidden />
            <T>Reading the log…</T>
          </p>
        )
      ) : (
        <CheckLogBody
          log={log}
          lines={lines}
          ranges={ranges}
          refreshing={logQuery.isPending}
          onRefresh={logQuery.refresh}
          onOpenLocation={onOpenLocation}
        />
      )}
    </section>
  );
}

function CheckLogBody({
  log,
  lines,
  ranges,
  refreshing,
  onRefresh,
  onOpenLocation,
}: {
  log: PullRequestCheckLog;
  lines: ReadonlyArray<string>;
  ranges: ReadonlyArray<CheckLogRange>;
  refreshing: boolean;
  onRefresh: () => void;
  onOpenLocation?: OpenLocation | undefined;
}) {
  const gt = useGT();
  const [full, setFull] = useState(false);
  const annotations = log.annotations ?? [];
  const annotated = new Set(
    annotations.map((annotation) => `${annotation.path}:${annotation.startLine ?? ""}`),
  );
  const mentioned = checkLogLocations(lines, ranges).filter(
    (location) => !annotated.has(`${location.path}:${location.line ?? ""}`),
  );
  const excerptIsWhole =
    ranges.length === 1 && ranges[0]?.start === 0 && ranges[0]?.end === lines.length;
  return (
    <div className="mt-3 flex flex-col gap-3">
      {annotations.length > 0 ? (
        <div className="flex flex-col">
          <h4 className="pb-1 text-xs font-medium text-muted-foreground">
            <T>Annotations</T>
          </h4>
          <ul className="flex flex-col divide-y divide-border/60 text-xs">
            {annotations.map((annotation, index) => (
              /* oxlint-disable-next-line react/no-array-index-key -- Annotations carry no id and hold no state. */
              <li key={index} className="flex min-w-0 items-start gap-2 py-1.5">
                <span
                  aria-hidden
                  className={cn(
                    "mt-1.5 size-1.5 shrink-0 rounded-full",
                    annotation.level === "failure" ? "bg-destructive" : "bg-muted-foreground",
                  )}
                />
                <span className="min-w-0 flex-1">
                  {annotation.path === null ? null : (
                    <>
                      <CheckLogLocationLink
                        location={{ path: annotation.path, line: annotation.startLine }}
                        onOpen={onOpenLocation}
                      />{" "}
                    </>
                  )}
                  <span className="wrap-anywhere whitespace-pre-wrap">
                    {annotation.title ? `${annotation.title}: ` : ""}
                    {annotation.message}
                  </span>
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {mentioned.length > 0 ? (
        <div className="flex flex-col">
          <h4 className="pb-1 text-xs font-medium text-muted-foreground">
            <T>Files named where it failed</T>
          </h4>
          <ul className="flex flex-col gap-0.5 text-xs">
            {mentioned.map((location) => (
              <li key={`${location.path}:${location.line ?? ""}`} className="min-w-0">
                <CheckLogLocationLink location={location} onOpen={onOpenLocation} />
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      {log.log === null ? (
        <p className="text-xs text-muted-foreground">
          {log.detail ?? gt("The host returned no log for this check.")}
        </p>
      ) : (
        <div className="flex flex-col gap-1">
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <h4 className="font-medium">
              {full || excerptIsWhole ? <T>Log</T> : <T>Where it failed</T>}
            </h4>
            {log.truncated ? (
              <span>{log.detail ?? gt("The last {count} lines.", { count: lines.length })}</span>
            ) : null}
            <span className="flex-1" />
            <Button size="xs" variant="ghost-muted" disabled={refreshing} onClick={onRefresh}>
              <T context="verb, button">Refresh</T>
            </Button>
            {excerptIsWhole ? null : (
              <Button size="xs" variant="ghost-muted" onClick={() => setFull(!full)}>
                {full ? <T>Show where it failed</T> : <T>Show the whole log</T>}
              </Button>
            )}
          </div>
          {full ? (
            <pre className="max-h-[60vh] overflow-auto rounded-md border border-border/60 bg-muted/40 p-2 font-mono text-2xs leading-4">
              {lines.join("\n")}
            </pre>
          ) : (
            <CheckLogExcerpt lines={lines} ranges={ranges} />
          )}
        </div>
      )}
    </div>
  );
}

function CheckLogLocationLink({
  location,
  onOpen,
}: {
  location: CheckLogLocation;
  onOpen?: OpenLocation | undefined;
}) {
  const label = location.line === null ? location.path : `${location.path}:${location.line}`;
  if (onOpen === undefined) {
    return <span className="font-mono wrap-anywhere text-muted-foreground">{label}</span>;
  }
  return (
    <button
      type="button"
      onClick={() => onOpen(location.path, location.line ?? undefined)}
      className="cursor-pointer font-mono wrap-anywhere text-muted-foreground underline decoration-muted-foreground/40 underline-offset-2 hover:text-foreground hover:decoration-foreground"
    >
      {label}
    </button>
  );
}

function CheckLogExcerpt({
  lines,
  ranges,
}: {
  lines: ReadonlyArray<string>;
  ranges: ReadonlyArray<CheckLogRange>;
}) {
  const gutter = String(lines.length).length;
  return (
    <div className="overflow-x-auto rounded-md border border-border/60 bg-muted/40 py-1 font-mono text-2xs leading-4">
      {ranges.map((range, index) => (
        <div key={range.start}>
          {index > 0 || range.start > 0 ? (
            <div aria-hidden className="px-2 text-muted-foreground">
              …
            </div>
          ) : null}
          {lines.slice(range.start, range.end).map((line, offset) => {
            const number = range.start + offset + 1;
            return (
              <div
                key={number}
                className={cn(
                  "flex gap-3 px-2 whitespace-pre",
                  isCheckLogFailureLine(line) && "bg-destructive/8 text-destructive-foreground",
                )}
              >
                <span
                  aria-hidden
                  className="shrink-0 text-right text-muted-foreground select-none"
                  style={{ width: `${gutter}ch` }}
                >
                  {number}
                </span>
                <span>{line}</span>
              </div>
            );
          })}
        </div>
      ))}
      {(ranges.at(-1)?.end ?? lines.length) < lines.length ? (
        <div aria-hidden className="px-2 text-muted-foreground">
          …
        </div>
      ) : null}
    </div>
  );
}
