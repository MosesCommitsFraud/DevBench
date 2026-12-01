import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";

import { isMissedFixedTimeRun, nextScheduledRunAt, parseTimeOfDay } from "./scheduleTimes.ts";

const losAngeles = (parts: { day: number; hour: number; minute: number }) =>
  DateTime.makeZonedUnsafe(
    { year: 2026, month: 7, second: 0, millisecond: 0, ...parts },
    { timeZone: "America/Los_Angeles", adjustForTimeZone: true },
  );

describe("schedule times", () => {
  it("skips to the next matching fixed-time weekday", () => {
    const next = nextScheduledRunAt(
      { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
      losAngeles({ day: 3, hour: 10, minute: 0 }),
    );
    const parts = next ? DateTime.toParts(next) : null;
    expect(parts?.weekDay).toBe(1);
    expect(parts?.hour).toBe(9);
    expect(parts?.minute).toBe(0);
  });

  it("advances an interval by at least a minute", () => {
    const from = losAngeles({ day: 3, hour: 10, minute: 0 });
    const next = nextScheduledRunAt({ type: "interval", everyMs: 1_000 }, from);
    expect(next && DateTime.toEpochMillis(next) - DateTime.toEpochMillis(from)).toBe(60_000);
  });

  it("reads 24-hour times", () => {
    expect(parseTimeOfDay(" 9:05 ")).toEqual({ hour: 9, minute: 5 });
    expect(parseTimeOfDay("23:59")).toEqual({ hour: 23, minute: 59 });
    expect(parseTimeOfDay("24:00")).toBeNull();
    expect(parseTimeOfDay("9am")).toBeNull();
  });

  it("skips a fixed time missed by more than ten minutes", () => {
    const dueAt = losAngeles({ day: 3, hour: 9, minute: 0 });
    const fixed = { type: "fixed_time", timeOfDay: "09:00" } as const;
    expect(isMissedFixedTimeRun(fixed, dueAt, losAngeles({ day: 3, hour: 9, minute: 10 }))).toBe(
      false,
    );
    expect(isMissedFixedTimeRun(fixed, dueAt, losAngeles({ day: 3, hour: 9, minute: 11 }))).toBe(
      true,
    );
    expect(
      isMissedFixedTimeRun(
        { type: "interval", everyMs: 60_000 },
        dueAt,
        losAngeles({ day: 4, hour: 9, minute: 0 }),
      ),
    ).toBe(false);
  });
});
