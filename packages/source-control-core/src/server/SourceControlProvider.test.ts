import { assert, it } from "@effect/vitest";

import {
  repositoryPathFromRemoteUrl,
  transportSafeSourceControlErrorValue,
} from "./SourceControlProvider.ts";

it("removes URL credentials, query parameters, and fragments from error transport values", () => {
  assert.strictEqual(
    transportSafeSourceControlErrorValue(
      "https://user:secret@example.test/org/repo/pull/42?token=secret#discussion",
    ),
    "https://example.test/org/repo/pull/42",
  );
});

it.each([
  ["git@github.com:example/devbench.git", "example/devbench"],
  ["git@github.com:/example/devbench.git", "example/devbench"],
  ["github.com:example/devbench.git", "example/devbench"],
  ["github.com:/example/devbench.git", "example/devbench"],
  ["gitlab.com:T3Tools/platform/devbench", "T3Tools/platform/devbench"],
  ["hg::user@host:Owner/Repo.git", null],
  ["https://github.com/example/devbench.git", "example/devbench"],
  ["https://github.com/example/devbench.git?view=compact", "example/devbench"],
  ["https://github.com/example/devbench.git#section", "example/devbench"],
  ["C:/repos/devbench", null],
  ["file:///tmp/example/devbench.git", null],
])("reads the repository path of %s", (remoteUrl, expected) => {
  assert.strictEqual(repositoryPathFromRemoteUrl(remoteUrl), expected);
});
