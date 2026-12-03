import { describe, expect, it } from "vite-plus/test";

import {
  groupSettledByMonth,
  matchesSettledFilters,
  settledPeriodRange,
  settledSearchFromUrl,
} from "./settledThreads.logic";

const now = Date.parse("2026-07-15T12:00:00.000Z");
const thread = (settledAt: string, pullRequests: ReadonlyArray<unknown> = []) => ({
  settledAt,
  latestUserMessageAt: null,
  latestRun: null,
  updatedAt: settledAt,
  pullRequests,
});

describe("settled thread filters", () => {
  it("drops unknown URL values", () => {
    expect(
      settledSearchFromUrl({ settledPeriod: "5d", settledPr: "x", settledQuery: " " }),
    ).toEqual({});
  });

  it("splits threads at the period's edge", () => {
    const recent = thread("2026-07-10T12:00:00.000Z");
    const old = thread("2026-01-10T12:00:00.000Z");
    const matches = (candidate: typeof recent, period: "7d" | "older") =>
      matchesSettledFilters(candidate, {
        range: settledPeriodRange(period, now),
        pullRequest: "all",
      });
    expect([matches(recent, "7d"), matches(old, "7d")]).toEqual([true, false]);
    expect([matches(recent, "older"), matches(old, "older")]).toEqual([false, true]);
  });

  it("filters by linked pull requests", () => {
    const range = settledPeriodRange("all", now);
    const linked = thread("2026-07-10T12:00:00.000Z", [{}]);
    expect(matchesSettledFilters(linked, { range, pullRequest: "with" })).toBe(true);
    expect(matchesSettledFilters(linked, { range, pullRequest: "without" })).toBe(false);
  });

  it("groups by month in order", () => {
    const groups = groupSettledByMonth([
      thread("2026-07-15T12:00:00.000Z"),
      thread("2026-07-10T12:00:00.000Z"),
      thread("2026-06-10T12:00:00.000Z"),
    ]);
    expect(groups.map((group) => group.threads.length)).toEqual([2, 1]);
  });
});
