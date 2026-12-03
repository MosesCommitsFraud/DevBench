import type { EnvironmentId } from "@devbench/contracts";
import { useGT } from "gt-react";

import { Dialog, DialogPopup, DialogTitle } from "../ui/dialog";
import { MachineDisplayView } from "./MachineDisplayView";

export interface MachineDisplayTarget {
  readonly environmentId: EnvironmentId;
  readonly machineId: string;
  readonly vmId: string | null;
  readonly label: string;
}

/** A VM's screen over the page, where there is no thread whose panel could show it. */
export function MachineDisplayDialog(props: {
  readonly target: MachineDisplayTarget | null;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const target = props.target;
  return (
    <Dialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open) props.onClose();
      }}
    >
      <DialogPopup
        closeButtonSize="icon-xs"
        className="h-[80vh] w-[min(80rem,95vw)] max-w-none overflow-hidden"
      >
        <DialogTitle className="sr-only">
          {gt("Screen of {vm}", { vm: target?.label ?? "" })}
        </DialogTitle>
        {target === null ? null : (
          <MachineDisplayView
            environmentId={target.environmentId}
            machineId={target.machineId}
            vmId={target.vmId}
            label={target.label}
            active
            onPoppedOut={props.onClose}
            toolbarClassName="pe-10"
          />
        )}
      </DialogPopup>
    </Dialog>
  );
}
