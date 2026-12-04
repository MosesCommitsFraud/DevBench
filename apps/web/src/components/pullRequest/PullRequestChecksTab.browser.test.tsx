import {
  EnvironmentId,
  ProjectId,
  SourceControlProviderKind,
  type PullRequestDetailView,
} from "@devbench/contracts";
import { expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

const state = vi.hoisted(() => ({
  rerun: vi.fn(),
  canRerun: true,
  openLink: vi.fn(async () => {}),
  logReads: [] as Array<string>,
}));

vi.mock(import("~/browser/useOpenLink"), () => ({ useOpenLink: () => state.openLink }));
vi.mock(import("~/state/use-atom-command"), async (original) => ({
  ...(await original()),
  useAtomCommand: (() => state.rerun) as never,
}));
vi.mock(import("~/state/pullRequests"), async (original) => {
  const actual = await original();
  const { Atom, AsyncResult } = await import("effect/reactivity");
  const allowed = Atom.make(true);
  const denied = Atom.make(false);
  const log = [
    "##[group]Run pnpm typecheck",
    "pnpm typecheck",
    "##[endgroup]",
    "src/a.ts(3,1): error TS2322: Type 'string' is not assignable to type 'number'.",
    "src/b.ts(9,2): error TS2304: Cannot find name 'x'.",
    "##[error]Process completed with exit code 2.",
  ].join("\n");
  const logs = Atom.family((check: string) =>
    Atom.make(
      AsyncResult.success({
        name: check,
        url: "https://github.com/owner/repo/actions/runs/1/job/2",
        log,
        truncated: false,
        detail: null,
        annotations: [
          {
            level: "failure",
            message: "Type 'string' is not assignable to type 'number'.",
            title: null,
            path: "src/a.ts",
            startLine: 3,
          },
        ],
      }),
    ),
  );
  return {
    ...actual,
    pullRequestEnvironment: {
      ...actual.pullRequestEnvironment,
      checkLog: (({ input }: { input: { check: string } }) => {
        state.logReads.push(input.check);
        return logs(input.check);
      }) as never,
      rerunChecks: {
        ...actual.pullRequestEnvironment.rerunChecks,
        permissionAtom: () => (state.canRerun ? allowed : denied),
      },
    },
  };
});

import "~/index.css";
import { render } from "../../../test/render";
import { PullRequestChecksTab } from "./PullRequestChecksTab";
import { usePullRequestCheckSelection } from "./pullRequestCheckSelection";

function setup() {
  state.rerun.mockReset();
  state.rerun.mockResolvedValue({
    _tag: "Success",
    value: [{ name: "typecheck", rerun: true, detail: null }],
  });
  state.canRerun = true;
  state.openLink.mockClear();
  state.logReads = [];
  usePullRequestCheckSelection.setState({ byPullRequest: {} });
}

const detail = {
  provider: SourceControlProviderKind.make("github"),
  projectId: ProjectId.make("project"),
  repository: "owner/repo",
  number: 1,
  url: "https://github.com/owner/repo/pull/1",
  checks: [
    { name: "unit", status: "success", description: null, url: null },
    {
      name: "typecheck",
      status: "failure",
      description: null,
      url: "https://github.com/owner/repo/actions/runs/1/job/2",
    },
  ],
} as unknown as PullRequestDetailView;

const tab = (onFixFinding = vi.fn(), onOpenLocation?: (path: string, line?: number) => void) => (
  <PullRequestChecksTab
    scrollerRef={() => {}}
    environmentId={EnvironmentId.make("environment")}
    threadRef={null}
    reference={{ projectId: detail.projectId, repository: "owner/repo", number: 1 }}
    detail={detail}
    checksStale={false}
    pendingFinding={null}
    fixCheckLabel="Fix"
    onFixFinding={onFixFinding}
    onOpenLocation={onOpenLocation}
    onRefreshChecks={() => {}}
  />
);

it("opens on the failing check with its annotations and where its log failed", async () => {
  setup();
  await using screen = await render(tab());
  const rows = screen.container.querySelectorAll("ul button");
  expect([...rows].map((row) => row.textContent)).toEqual([
    expect.stringContaining("typecheck"),
    expect.stringContaining("unit"),
  ]);
  expect(rows[0]?.getAttribute("aria-current")).toBe("true");
  expect(state.logReads).toEqual(["typecheck"]);
  await expect.element(screen.getByText("src/a.ts:3")).toBeVisible();
  expect(screen.container.innerText).toContain("error TS2322");
});

it("hands the failure and its log excerpt to an agent", async () => {
  setup();
  const onFixFinding = vi.fn();
  await using screen = await render(tab(onFixFinding));
  await userEvent.click(screen.getByRole("button", { name: "Fix" }));
  expect(onFixFinding).toHaveBeenCalledWith(
    expect.objectContaining({
      kind: "check",
      check: expect.objectContaining({ name: "typecheck" }),
      log: expect.objectContaining({
        excerpt: expect.stringContaining("error TS2322"),
        annotations: [expect.objectContaining({ path: "src/a.ts" })],
      }),
    }),
  );
});

it("re-runs the check and keeps the host's page as a secondary link", async () => {
  setup();
  await using screen = await render(tab());
  await userEvent.click(screen.getByRole("button", { name: "Re-run" }));
  expect(state.rerun).toHaveBeenCalledWith({
    environmentId: "environment",
    input: expect.objectContaining({ number: 1, check: "typecheck" }),
  });
  await userEvent.click(screen.getByRole("button", { name: "Open on GitHub" }));
  expect(state.openLink).toHaveBeenCalledWith("https://github.com/owner/repo/actions/runs/1/job/2");
});

it("hides Re-run without the right to write to the host", async () => {
  setup();
  state.canRerun = false;
  await using screen = await render(tab());
  await expect.element(screen.getByRole("button", { name: "Fix" })).toBeVisible();
  expect(screen.container.innerText).not.toContain("Re-run");
});

it("shows a passing check the reader picks, without offering a fix", async () => {
  setup();
  await using screen = await render(tab());
  await userEvent.click(screen.getByRole("button", { name: /unit/ }));
  expect(screen.container.querySelector("ul button[aria-current]")?.textContent).toContain("unit");
  expect(screen.container.innerText).toContain("The host keeps no log for this check.");
  expect(screen.container.innerText).not.toContain("Re-run");
});

it("names the failed step and opens the files and lines the check points at", async () => {
  setup();
  const onOpenLocation = vi.fn();
  await using screen = await render(tab(vi.fn(), onOpenLocation));
  await expect.element(screen.getByText("Run pnpm typecheck")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "src/a.ts:3" }));
  expect(onOpenLocation).toHaveBeenLastCalledWith("src/a.ts", 3);
  // Named in the log but not annotated.
  await userEvent.click(screen.getByRole("button", { name: "src/b.ts:9" }));
  expect(onOpenLocation).toHaveBeenLastCalledWith("src/b.ts", 9);
});

it("shows file locations as text where the host serves no diff", async () => {
  setup();
  await using screen = await render(tab());
  await expect.element(screen.getByText("src/a.ts:3")).toBeVisible();
  expect(screen.container.querySelector("button.font-mono")).toBeNull();
});
