import { describe, expect, it } from "vite-plus/test";

import {
  checkLogExcerptRanges,
  checkLogExcerptText,
  checkLogFailingStep,
  checkLogLocations,
  checkLogLines,
  isCheckLogFailureLine,
  orderPullRequestChecks,
  pullRequestCheckHasLog,
  pullRequestChecksUrl,
  selectPullRequestCheck,
} from "./pullRequestCheckLog.logic";

const filler = (count: number, label = "noise") =>
  Array.from({ length: count }, (_, index) => `${label} ${index}`);

describe("checkLogLines", () => {
  it("drops colour codes, Actions timestamps and trailing blank lines", () => {
    expect(
      checkLogLines(
        "2024-05-01T10:00:00.1234567Z \u001b[31mError\u001b[0m: boom\r\n2024-05-01T10:00:01Z done\n\n",
      ),
    ).toEqual(["Error: boom", "done"]);
  });
});

describe("isCheckLogFailureLine", () => {
  it("matches failures and ignores counts of none", () => {
    expect(isCheckLogFailureLine("src/a.ts(3,1): error TS2322: nope")).toBe(true);
    expect(isCheckLogFailureLine(" FAIL  src/a.test.ts > adds")).toBe(true);
    expect(isCheckLogFailureLine("##[error]Process completed with exit code 1.")).toBe(true);
    expect(isCheckLogFailureLine("Found 0 errors.")).toBe(false);
    expect(isCheckLogFailureLine("terror")).toBe(false);
    expect(isCheckLogFailureLine("installed 12 packages")).toBe(false);
  });
});

describe("checkLogExcerptRanges", () => {
  it("shows a short failing step whole, from its group to its error", () => {
    const lines = [
      ...filler(100, "setup"),
      "##[group]Run pnpm test",
      "pnpm test",
      "##[endgroup]",
      "Error: expected 1 to be 2",
      "##[error]Process completed with exit code 1.",
      "Post job cleanup.",
    ];
    expect(checkLogExcerptRanges(lines)).toEqual([{ start: 100, end: 105 }]);
  });

  it("shows the lines around each failure of a long step, earliest first", () => {
    const lines = [
      "##[group]Run pnpm typecheck",
      ...filler(100),
      "src/a.ts(3,1): error TS2322: first",
      ...filler(100),
      "src/b.ts(9,1): error TS2322: second",
      ...filler(10),
      "##[error]Process completed with exit code 2.",
    ];
    expect(checkLogExcerptRanges(lines, { maxLines: 20, context: 2 })).toEqual([
      { start: 99, end: 104 },
      { start: 200, end: 205 },
    ]);
  });

  it("merges failures that sit close together and stops at the budget", () => {
    const lines = [
      ...filler(50),
      "Error: one",
      "Error: two",
      ...filler(50),
      "Error: three",
      ...filler(50),
    ];
    expect(checkLogExcerptRanges(lines, { maxLines: 8, context: 1 })).toEqual([
      { start: 49, end: 53 },
      { start: 101, end: 104 },
    ]);
    expect(checkLogExcerptRanges(lines, { maxLines: 3, context: 1 })).toEqual([
      { start: 49, end: 52 },
    ]);
  });

  it("shows the end of a long log that names no failure", () => {
    expect(checkLogExcerptRanges(filler(100), { maxLines: 10 })).toEqual([{ start: 90, end: 100 }]);
    expect(checkLogExcerptRanges([])).toEqual([]);
  });
});

describe("checkLogExcerptText", () => {
  it("marks the lines left out", () => {
    const lines = ["a", "b", "c", "d", "e", "f"];
    expect(
      checkLogExcerptText(lines, [
        { start: 1, end: 2 },
        { start: 3, end: 5 },
      ]),
    ).toBe("…\nb\n…\nd\ne\n…");
    expect(checkLogExcerptText(lines, [{ start: 0, end: 6 }])).toBe("a\nb\nc\nd\ne\nf");
  });
});

describe("check selection", () => {
  const check = (name: string, status: "failure" | "success" | "pending" | "cancelled") => ({
    name,
    status,
  });

  it("puts failing checks first and keeps the host's order otherwise", () => {
    const ordered = orderPullRequestChecks([
      check("build", "success"),
      check("e2e", "pending"),
      check("lint", "failure"),
      check("deploy", "cancelled"),
    ]);
    expect(ordered.map(({ name }) => name)).toEqual(["lint", "deploy", "e2e", "build"]);
  });

  it("selects the requested check, else the first failing one", () => {
    const ordered = [check("lint", "failure"), check("build", "success")];
    expect(selectPullRequestCheck(ordered, "build")?.name).toBe("build");
    expect(selectPullRequestCheck(ordered, "gone")?.name).toBe("lint");
    expect(selectPullRequestCheck(ordered, null)?.name).toBe("lint");
    expect(selectPullRequestCheck([check("build", "success")], null)).toBeNull();
  });

  it("reads logs only of settled checks the host links", () => {
    expect(pullRequestCheckHasLog({ status: "failure", url: "https://x/job/1" })).toBe(true);
    expect(pullRequestCheckHasLog({ status: "pending", url: "https://x/job/1" })).toBe(false);
    expect(pullRequestCheckHasLog({ status: "failure", url: null })).toBe(false);
  });

  it("links a change request's checks page", () => {
    expect(pullRequestChecksUrl("https://github.com/o/r/pull/12/#issuecomment-1")).toBe(
      "https://github.com/o/r/pull/12/checks",
    );
    expect(pullRequestChecksUrl("https://gitlab.com/g/p/-/merge_requests/3")).toBe(
      "https://gitlab.com/g/p/-/merge_requests/3/pipelines",
    );
    expect(pullRequestChecksUrl("not a url")).toBe("not a url");
  });
});

describe("checkLogFailingStep", () => {
  it("names the step whose group holds the error", () => {
    expect(
      checkLogFailingStep([
        "##[group]Run pnpm install",
        "##[endgroup]",
        "##[group]Run pnpm typecheck",
        "src/a.ts(3,1): error TS2322: nope",
        "##[error]Process completed with exit code 2.",
      ]),
    ).toBe("Run pnpm typecheck");
  });

  it("names nothing in a log without step markers", () => {
    expect(checkLogFailingStep(["Error: boom"])).toBeNull();
  });
});

describe("checkLogLocations", () => {
  const whole = (lines: ReadonlyArray<string>) => [{ start: 0, end: lines.length }];

  it("reads repository files and lines from failing lines, once each", () => {
    const lines = [
      "src/a.ts(3,1): error TS2322: first",
      "src/a.ts(3,1): error TS2322: again",
      " FAIL  apps/web/src/b.test.ts:12:5 > adds",
      "Error: at /home/runner/work/repo/repo/packages/c/index.js:40:2",
      String.raw`error in D:\a\repo\repo\scripts\run.mjs:7`,
      "Error: Cannot find module ./lib/util.js",
      "src/ok.ts:1:1 passes",
    ];
    expect(checkLogLocations(lines, whole(lines))).toEqual([
      { path: "src/a.ts", line: 3 },
      { path: "apps/web/src/b.test.ts", line: 12 },
      { path: "packages/c/index.js", line: 40 },
      { path: "scripts/run.mjs", line: 7 },
    ]);
  });

  it("leaves out dependencies, paths outside the checkout and host names", () => {
    const lines = [
      "Error: at node_modules/pkg/index.js:1:1",
      "Error: at /usr/lib/node/x.js:2:1",
      "Error: connect ECONNREFUSED example.com:443",
      "Error: at ../outside/x.ts:3",
    ];
    expect(checkLogLocations(lines, whole(lines))).toEqual([]);
  });
});
