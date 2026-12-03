import { scopeProjectRef } from "@devbench/client-runtime/environment";
import {
  AuthOrchestrationOperateScope,
  type EnvironmentId,
  type IssueComment,
  type IssueDetail,
  type IssueRef,
  type ScopedThreadRef,
} from "@devbench/contracts";
import { msg, T, useGT } from "gt-react";
import { MessageSquarePlusIcon } from "lucide-react";
import { useState } from "react";

import type { DraftId } from "~/composerDraftStore";
import { useNewThreadHandler } from "~/hooks/useHandleNewThread";
import { m } from "~/i18n/messages";
import { useEnvironmentScope } from "~/state/session";

import { writeHandoffToComposer } from "../pullRequest/usePullRequestActions";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { toastManager } from "../ui/toast";
import { buildIssueChatContext, ISSUE_CHAT_PROMPT } from "./issueChatContext";

/** Puts the issue into the chat it is shown beside, or into a new thread in its project. */
export function IssueChatButton({
  environmentId,
  reference,
  detail,
  comments,
  composerDraftTarget,
}: {
  environmentId: EnvironmentId;
  reference: IssueRef;
  detail: IssueDetail;
  comments: ReadonlyArray<IssueComment>;
  composerDraftTarget: ScopedThreadRef | DraftId | null;
}) {
  const gt = useGT();
  const newThread = useNewThreadHandler();
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const [opening, setOpening] = useState(false);
  if (!canOperate) return null;

  const context = () => buildIssueChatContext(reference, detail, comments);
  if (composerDraftTarget !== null) {
    return (
      <SharedTooltipTrigger
        render={
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={gt("Add to chat")}
            onClick={() => {
              writeHandoffToComposer(composerDraftTarget, {
                prompt: "",
                reviewComments: [context()],
              });
              toastManager.add({
                type: "success",
                title: m(msg("Added to the composer")),
              });
            }}
          />
        }
        label={<T>Add to chat</T>}
      >
        <MessageSquarePlusIcon aria-hidden className="size-3.5" />
      </SharedTooltipTrigger>
    );
  }

  const start = async () => {
    setOpening(true);
    const opened = await newThread(scopeProjectRef(environmentId, reference.projectId)).catch(
      () => null,
    );
    setOpening(false);
    if (opened === null) {
      toastManager.add({
        type: "error",
        title: m(msg("Could not open a thread")),
        description: m(msg("Try again from the project, or open a thread first.")),
      });
      return;
    }
    writeHandoffToComposer(opened.draftId, {
      prompt: ISSUE_CHAT_PROMPT,
      reviewComments: [context()],
    });
  };
  return (
    <Button size="xs" variant="outline" disabled={opening} onClick={() => void start()}>
      <MessageSquarePlusIcon aria-hidden className="size-3.5" />
      <T>Work on this</T>
    </Button>
  );
}
