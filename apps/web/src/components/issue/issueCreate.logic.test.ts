import type { IssueScopeTarget } from "@devbench/client-runtime/issue-list";
import type {
  EnvironmentId,
  IssueTrackerKind,
  IssueTrackerSummary,
  ProjectId,
} from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  buildIssueCreateInput,
  issueCreateTargetKey,
  resolveIssueCreateTarget,
} from "./issueCreate.logic";

const target = (
  scope: string,
  capabilities: Partial<NonNullable<IssueTrackerSummary["capabilities"]>> = {},
): IssueScopeTarget => ({
  environmentId: "env-1" as EnvironmentId,
  input: {
    projectId: "api" as ProjectId,
    tracker: "github" as IssueTrackerKind,
    host: "github.com",
    scope,
  },
  tracker: {
    tracker: "github" as IssueTrackerKind,
    host: "github.com",
    projectCount: 1,
    capabilities: { create: true, ...capabilities } as IssueTrackerSummary["capabilities"],
    configured: true,
    detail: null,
  },
});

const label = { name: "bug", color: null, description: null };
const person = { id: "U1", login: "ada", name: null, avatarUrl: null };

describe("resolveIssueCreateTarget", () => {
  it("keeps the picked scope while it is offered and falls back to the first", () => {
    const targets = [target("acme/api"), target("acme/web")];
    expect(resolveIssueCreateTarget(targets, issueCreateTargetKey(targets[1]!))?.input.scope).toBe(
      "acme/web",
    );
    expect(resolveIssueCreateTarget(targets, "gone")?.input.scope).toBe("acme/api");
    expect(resolveIssueCreateTarget(targets, null)?.input.scope).toBe("acme/api");
    expect(resolveIssueCreateTarget([], null)).toBeNull();
  });

  it("compares hosts and scopes without case", () => {
    const lower = target("acme/api");
    const upper = { ...lower, input: { ...lower.input, scope: "ACME/API", host: "GitHub.com" } };
    expect(issueCreateTargetKey(upper)).toBe(issueCreateTargetKey(lower));
  });
});

describe("buildIssueCreateInput", () => {
  it("needs a title and trims it, keeping the body's markdown as written", () => {
    const draft = { title: "  ", body: "", labels: [], assignees: [] };
    expect(buildIssueCreateInput(target("acme/api"), draft)).toBeNull();
    expect(
      buildIssueCreateInput(target("acme/api"), {
        ...draft,
        title: " Crash on start ",
        body: "    indented code",
      }),
    ).toEqual({
      projectId: "api",
      tracker: "github",
      host: "github.com",
      scope: "acme/api",
      title: "Crash on start",
      body: "    indented code",
      labels: [],
      assignees: [],
    });
  });

  it("sends labels by name and people by id only where the tracker takes them", () => {
    const draft = { title: "Crash", body: " \n", labels: [label], assignees: [person] };
    expect(
      buildIssueCreateInput(target("acme/api", { labels: true, assignees: true }), draft),
    ).toMatchObject({ body: "", labels: ["bug"], assignees: ["U1"] });
    expect(buildIssueCreateInput(target("acme/api"), draft)).toMatchObject({
      labels: [],
      assignees: [],
    });
  });
});
