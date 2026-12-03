import {
  COMPOSER_CONTEXT_REVIEW_TEXT_MAX_CHARS,
  ReviewCommentContextRecord,
  type IssueComment,
  type IssueDetail,
  type IssueListEntry,
  type IssueRef,
} from "@devbench/contracts";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { reviewCommentContextRecord } from "~/lib/composerContextRecords";

import { buildIssueChatContext, buildIssueReferenceContext } from "./issueChatContext";

const isReviewCommentContextRecord = Schema.is(ReviewCommentContextRecord);

const reference = {
  projectId: "project-1",
  tracker: "github",
  scope: "owner/repo",
  key: "7",
} as IssueRef;
const detail = {
  host: "github.com",
  displayKey: "#7",
  title: "Login fails",
  url: "https://github.com/owner/repo/issues/7",
  state: { category: "open", name: "Open" },
  labels: [],
  body: "Steps to reproduce",
} as unknown as IssueDetail;
const comment = (id: string, body: string): IssueComment => ({
  id,
  author: null,
  body,
  createdAt: "2026-01-01T00:00:00.000Z",
  url: null,
});

describe("buildIssueChatContext", () => {
  it("carries the description, the comments and what links the issue", () => {
    const record = reviewCommentContextRecord(
      buildIssueChatContext(reference, detail, [comment("1", "first"), comment("2", "second")]),
    );
    expect(isReviewCommentContextRecord(record)).toBe(true);
    expect(record.label).toBe("#7 Login fails");
    expect(record.text).toContain("Steps to reproduce");
    expect(record.text.indexOf("first")).toBeLessThan(record.text.indexOf("second"));
    expect(record.issue).toMatchObject({ host: "github.com", scope: "owner/repo", key: "7" });
  });

  it.each([
    ["a long description", { ...detail, body: "x".repeat(40_000) }, [comment("1", "late")]],
    [
      "long comments",
      detail,
      [comment("1", "y".repeat(40_000)), comment("2", "newest"), comment("3", "last")],
    ],
  ])("stays within the limit with %s and says what is missing", (_name, issue, comments) => {
    const { text } = buildIssueChatContext(reference, issue, comments);
    expect(text.length).toBeLessThanOrEqual(COMPOSER_CONTEXT_REVIEW_TEXT_MAX_CHARS);
    expect(text).toContain("1 older comments left out.");
    expect(text).toContain("read_issue");
  });
});

it("mentions an issue by reference and still links it on send", () => {
  const record = reviewCommentContextRecord(
    buildIssueReferenceContext({ ...detail, ...reference, host: "github.com" } as IssueListEntry),
  );
  expect(isReviewCommentContextRecord(record)).toBe(true);
  expect(record.label).toBe("#7 Login fails");
  expect(record.text).toContain("https://github.com/owner/repo/issues/7");
  expect(record.text).toContain("read_issue");
  expect(record.issue).toMatchObject({ projectId: "project-1", host: "github.com", key: "7" });
});
