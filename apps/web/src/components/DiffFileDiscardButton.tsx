import { useGT } from "gt-react";
import { Undo2Icon } from "lucide-react";

import { useInlineActionConfirm } from "./pullRequest/useInlineActionConfirm";
import { Button } from "./ui/button";
import { SharedTooltipTrigger } from "./ui/shared-tooltip";

/** Asks once more in place, since what it throws away is in no commit. */
export function DiffFileDiscardButton({
  filePath,
  disabled,
  onDiscard,
}: {
  filePath: string;
  disabled: boolean;
  onDiscard: (path: string) => void;
}) {
  const gt = useGT();
  const confirm = useInlineActionConfirm(filePath);
  const armed = confirm.isArmed("discard");
  return (
    <SharedTooltipTrigger
      render={
        <Button
          size={armed ? "xs" : "icon-micro"}
          variant={armed ? "destructive-outline" : "ghost-muted"}
          disabled={disabled}
          aria-label={armed ? gt("Confirm discard") : gt("Discard changes")}
          {...confirm.props("discard", () => onDiscard(filePath))}
        />
      }
      label={gt("Discard changes")}
    >
      {armed ? gt("Discard?") : <Undo2Icon className="size-3" />}
    </SharedTooltipTrigger>
  );
}
