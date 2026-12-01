import type { IssueScopeTarget } from "@devbench/client-runtime/issue-list";
import {
  EnvironmentId,
  ProjectId,
  type IssueTrackerKind,
  type IssueTrackerSummary,
} from "@devbench/contracts";
import * as Cause from "effect/Cause";
import { expect, it, vi } from "vite-plus/test";
import { page, userEvent } from "vite-plus/test/browser";

const state = vi.hoisted(() => ({
  create: vi.fn(),
  refreshed: [] as Array<string>,
}));

vi.mock(import("~/state/use-atom-command"), async (original) => ({
  ...(await original()),
  useAtomCommand: (() => state.create) as never,
}));
vi.mock(import("~/state/entities"), async (original) => ({
  ...(await original()),
  useProjects: () => [],
}));
vi.mock(import("~/state/issues"), async (original) => ({
  ...(await original()),
  refreshIssueLists: (environmentId: string) => {
    state.refreshed.push(environmentId);
  },
}));

import "~/index.css";
import { render } from "../../../test/render";
import { IssueCreateDialog } from "./IssueCreateDialog";

const target = (scope: string): IssueScopeTarget => ({
  environmentId: EnvironmentId.make("environment"),
  input: {
    projectId: ProjectId.make("project"),
    tracker: "github" as IssueTrackerKind,
    host: "github.com",
    scope,
  },
  tracker: {
    tracker: "github" as IssueTrackerKind,
    host: "github.com",
    projectCount: 1,
    capabilities: { create: true } as IssueTrackerSummary["capabilities"],
    configured: true,
    detail: null,
  },
});

function setup() {
  state.create.mockReset();
  state.refreshed = [];
}

async function openDialog(targets = [target("acme/api")]) {
  const onCreated = vi.fn();
  const onOpenChange = vi.fn();
  const screen = await render(
    <IssueCreateDialog open onOpenChange={onOpenChange} targets={targets} onCreated={onCreated} />,
  );
  return Object.assign(screen, {
    onCreated,
    onOpenChange,
    title: page.getByRole("textbox", { name: "Title" }),
    body: page.getByRole("textbox", { name: "Description" }),
    create: page.getByRole("button", { name: "Create issue" }),
  });
}

it("files the issue in the only scope and hands back the new key", async () => {
  setup();
  state.create.mockResolvedValue({
    _tag: "Success",
    value: { key: "42", displayKey: "#42", url: "https://github.com/acme/api/issues/42" },
  });
  await using dialog = await openDialog();
  await expect.element(dialog.title).toHaveFocus();
  await expect.element(dialog.create).toBeDisabled();

  await dialog.title.fill("  Crash on start ");
  await dialog.body.fill("Steps:\n\n1. Open it");
  await userEvent.click(dialog.create);

  expect(state.create).toHaveBeenCalledWith({
    environmentId: "environment",
    input: {
      projectId: "project",
      tracker: "github",
      host: "github.com",
      scope: "acme/api",
      title: "Crash on start",
      body: "Steps:\n\n1. Open it",
      labels: [],
      assignees: [],
    },
  });
  expect(state.refreshed).toEqual(["environment"]);
  expect(dialog.onCreated).toHaveBeenCalledWith(
    expect.objectContaining({ input: expect.objectContaining({ scope: "acme/api" }) }),
    expect.objectContaining({ key: "42" }),
  );
  expect(dialog.onOpenChange).toHaveBeenCalledWith(false);
});

it("keeps the draft and shows why the tracker refused it", async () => {
  setup();
  state.create.mockResolvedValue({
    _tag: "Failure",
    cause: Cause.fail(new Error("Blank issues are off.")),
  });
  await using dialog = await openDialog();
  await dialog.title.fill("Crash");
  await userEvent.keyboard("{Enter}");

  await expect.element(page.getByRole("alert")).toHaveTextContent("Blank issues are off.");
  await expect.element(dialog.title).toHaveValue("Crash");
  expect(dialog.onCreated).not.toHaveBeenCalled();
  expect(dialog.onOpenChange).not.toHaveBeenCalledWith(false);
});

it("files in the scope picked from several", async () => {
  setup();
  state.create.mockResolvedValue({
    _tag: "Success",
    value: { key: "1", displayKey: "#1", url: "https://github.com/acme/web/issues/1" },
  });
  await using dialog = await openDialog([target("acme/api"), target("acme/web")]);
  await userEvent.click(page.getByRole("button", { name: /Tracker: GitHub · acme\/api/ }));
  await userEvent.click(page.getByRole("menuitemradio", { name: /acme\/web/ }));
  await dialog.title.fill("Broken link");
  await userEvent.click(dialog.create);
  expect(state.create).toHaveBeenCalledWith({
    environmentId: "environment",
    input: expect.objectContaining({ scope: "acme/web", title: "Broken link" }),
  });
});
