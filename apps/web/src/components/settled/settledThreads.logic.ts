import type { EnvironmentThreadShell } from "@devbench/client-runtime/state/models";
import { resolveSettledThreadTimestamp } from "@devbench/client-runtime/state/thread-sort";

const DAY_MS = 24 * 60 * 60 * 1000;

export type SettledPeriod = "all" | "7d" | "30d" | "90d" | "older";
export type SettledPullRequestFilter = "all" | "with" | "without";

/** Key names no other route uses: the router merges every route's search into one type. */
export interface SettledSearch {
  readonly settledQuery?: string | undefined;
  /** `pullRequestProjectKey` of the one project shown. */
  readonly settledProject?: string | undefined;
  readonly settledIn?: string | undefined;
  readonly settledPeriod?: Exclude<SettledPeriod, "all"> | undefined;
  readonly settledPr?: Exclude<SettledPullRequestFilter, "all"> | undefined;
}

const text = (value: unknown) => {
  // The router reads a bare `settledQuery=42` as a number.
  const raw = typeof value === "number" ? String(value) : value;
  return typeof raw === "string" && raw.trim() ? raw.slice(0, 200) : undefined;
};

// Every key is an own key, so a raw value from the parent's unvalidated search cannot show through.
export const settledSearchFromUrl = (raw: Record<string, unknown>): SettledSearch => ({
  settledQuery: text(raw.settledQuery),
  settledProject: text(raw.settledProject),
  settledIn: text(raw.settledIn),
  settledPeriod:
    raw.settledPeriod === "7d" ||
    raw.settledPeriod === "30d" ||
    raw.settledPeriod === "90d" ||
    raw.settledPeriod === "older"
      ? raw.settledPeriod
      : undefined,
  settledPr: raw.settledPr === "with" || raw.settledPr === "without" ? raw.settledPr : undefined,
});

/** The settle times a period covers: at or after `from`, and before `to`. */
export function settledPeriodRange(
  period: SettledPeriod,
  nowMs: number,
): { readonly from: number | null; readonly to: number | null } {
  switch (period) {
    case "all":
      return { from: null, to: null };
    case "7d":
      return { from: nowMs - 7 * DAY_MS, to: null };
    case "30d":
      return { from: nowMs - 30 * DAY_MS, to: null };
    case "90d":
      return { from: nowMs - 90 * DAY_MS, to: null };
    case "older":
      return { from: null, to: nowMs - 90 * DAY_MS };
  }
}

type SettledThread = Pick<
  EnvironmentThreadShell,
  "settledAt" | "latestUserMessageAt" | "latestRun" | "updatedAt"
>;

function settledTimeMs(thread: SettledThread): number {
  const timestamp = resolveSettledThreadTimestamp(thread);
  return timestamp === null ? 0 : Date.parse(timestamp);
}

export function matchesSettledFilters(
  thread: SettledThread & { readonly pullRequests: ReadonlyArray<unknown> },
  filters: {
    readonly range: ReturnType<typeof settledPeriodRange>;
    readonly pullRequest: SettledPullRequestFilter;
  },
): boolean {
  const linked = thread.pullRequests.length > 0;
  if (filters.pullRequest === "with" && !linked) return false;
  if (filters.pullRequest === "without" && linked) return false;
  const time = settledTimeMs(thread);
  const { from, to } = filters.range;
  return (from === null || time >= from) && (to === null || time < to);
}

/** Consecutive threads of one calendar month, in the given (newest first) order. */
export function groupSettledByMonth<T extends SettledThread>(threads: ReadonlyArray<T>) {
  const groups: Array<{ key: string; date: Date; threads: T[] }> = [];
  for (const thread of threads) {
    const date = new Date(settledTimeMs(thread));
    const key = `${date.getFullYear()}-${date.getMonth()}`;
    const last = groups.at(-1);
    if (last?.key === key) last.threads.push(thread);
    else groups.push({ key, date, threads: [thread] });
  }
  return groups;
}
