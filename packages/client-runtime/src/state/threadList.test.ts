import { EnvironmentId, ThreadId } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import { searchThreadList } from "./threadList.ts";
import { threadSearchMatchKey } from "./threadSearch.ts";

const localEnvironmentId = EnvironmentId.make("environment-local");

describe("searchThreadList", () => {
  const searchThread = (id: string, title: string, latestUserMessageAt: string) => ({
    environmentId: localEnvironmentId,
    id: ThreadId.make(id),
    title,
    branch: null,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: latestUserMessageAt,
    latestUserMessageAt,
    opens: null,
  });
  const threads = [
    searchThread("thread-1", "Fix workspace search", "2026-10-20T00:00:00.000Z"),
    searchThread("thread-2", "Review providers", "2026-10-22T00:00:00.000Z"),
    searchThread("thread-3", "WORKTREE cleanup", "2026-09-01T00:00:00.000Z"),
    searchThread("thread-4", "Homework notes", "2026-10-22T00:00:00.000Z"),
  ];
  const now = Date.parse("2026-10-23T00:00:00.000Z");
  const contentKeys = (...ids: ReadonlyArray<string>) =>
    new Set(
      ids.map((id) =>
        threadSearchMatchKey({ environmentId: localEnvironmentId, threadId: ThreadId.make(id) }),
      ),
    );

  it("ranks word matches by recent use, then lists message matches once", () => {
    expect(searchThreadList(threads, "work", contentKeys("thread-1", "thread-2"), now)).toEqual({
      titleMatches: [threads[0], threads[2], threads[3]],
      contentMatches: [threads[1]],
    });
  });

  it("matches project titles and environment labels when provided", () => {
    const remoteEnvironmentId = EnvironmentId.make("environment-remote");
    const multiEnvThreads = [
      searchThread("thread-local", "Fix auth", "2026-10-20T00:00:00.000Z"),
      {
        ...searchThread("thread-remote", "Fix auth", "2026-10-20T00:00:00.000Z"),
        environmentId: remoteEnvironmentId,
      },
    ];
    const result = searchThreadList(multiEnvThreads, "beebox auth", new Set(), now, {
      projectTitleOf: () => "devbench",
      environmentLabelOf: (thread) =>
        thread.environmentId === remoteEnvironmentId ? "BeeBox" : "MacBook",
    });
    expect(result.titleMatches.map((thread) => thread.id)).toEqual(["thread-remote"]);
  });

  it("keeps message matches visible when titleLimit trims overflow title matches", () => {
    const result = searchThreadList(threads, "work", contentKeys("thread-4", "thread-2"), now, {
      titleLimit: 1,
    });
    expect(result.titleMatches.map((thread) => thread.id)).toEqual(["thread-1"]);
    expect(result.contentMatches.map((thread) => thread.id)).toEqual(["thread-4", "thread-2"]);
  });
});
