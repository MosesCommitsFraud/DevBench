import { EnvironmentId, ThreadId } from "@devbench/contracts";
import { expect, it } from "vite-plus/test";

import { scopedThreadKey } from "@devbench/client-runtime/environment";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { retainThreadOverlaysForThread } from "~/components/chat/threadOverlayRetention";
import {
  closeThreadWorkspaceDialog,
  openThreadWorkspaceDialog,
  threadWorkspaceDialogAtom,
} from "./threadWorkspace";

it("closes the workspace dialog only while it still shows the request that asks", () => {
  appAtomRegistry.reset();
  const thread = {
    environmentId: EnvironmentId.make("environment"),
    threadId: ThreadId.make("thread"),
  };
  openThreadWorkspaceDialog(thread, "project");
  const first = appAtomRegistry.get(threadWorkspaceDialogAtom);
  openThreadWorkspaceDialog(thread, "project");
  const second = appAtomRegistry.get(threadWorkspaceDialogAtom);
  if (first === null || second === null) throw new Error("dialog did not open");

  closeThreadWorkspaceDialog(first);
  expect(appAtomRegistry.get(threadWorkspaceDialogAtom)).toBe(second);

  closeThreadWorkspaceDialog(second);
  expect(appAtomRegistry.get(threadWorkspaceDialogAtom)).toBeNull();
  appAtomRegistry.reset();
});

it("closes the workspace dialog when the route leaves its thread", () => {
  appAtomRegistry.reset();
  const threadA = {
    environmentId: EnvironmentId.make("environment"),
    threadId: ThreadId.make("thread"),
  };
  const threadB = { ...threadA, threadId: ThreadId.make("other-thread") };
  openThreadWorkspaceDialog(threadA, "project");

  retainThreadOverlaysForThread(scopedThreadKey(threadA));
  expect(appAtomRegistry.get(threadWorkspaceDialogAtom)).toEqual({
    thread: threadA,
    mode: "project",
  });

  retainThreadOverlaysForThread(scopedThreadKey(threadB));
  expect(appAtomRegistry.get(threadWorkspaceDialogAtom)).toBeNull();
  appAtomRegistry.reset();
});
