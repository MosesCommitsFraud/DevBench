import type { MachineVmState } from "@devbench/contracts";
import { useGT } from "gt-react";

import { cn } from "../../lib/utils";
import type { MachineState } from "../settings/machinesSettings.logic";

const DOT: Readonly<Record<MachineState, string>> = {
  online: "bg-success",
  asleep: "bg-muted-foreground/50",
  offline: "bg-muted-foreground/50",
  error: "bg-destructive",
  unknown: "border border-muted-foreground/50",
};

function useMachineStateLabel() {
  const gt = useGT();
  return (state: MachineState) =>
    ({
      online: gt("Online", { $context: "machine status" }),
      asleep: gt("Asleep", { $context: "machine status" }),
      offline: gt("Offline", { $context: "machine status" }),
      error: gt("Connection failed", { $context: "machine status" }),
      unknown: gt("Unknown", { $context: "machine status" }),
    })[state];
}

function useVmStateLabel() {
  const gt = useGT();
  return (state: MachineVmState) =>
    ({
      running: gt("Running", { $context: "virtual machine state" }),
      paused: gt("Paused", { $context: "virtual machine state" }),
      "shut-off": gt("Off", { $context: "virtual machine state" }),
      "in-shutdown": gt("Shutting down", { $context: "virtual machine state" }),
      crashed: gt("Crashed", { $context: "virtual machine state" }),
      suspended: gt("Suspended", { $context: "virtual machine state" }),
      unknown: gt("Unknown", { $context: "virtual machine state" }),
    })[state];
}

/** A dot and a word: green when it answers, grey when it sleeps, red when SSH fails. */
export function MachineStatusText(props: {
  readonly state: MachineState;
  readonly className?: string;
}) {
  const label = useMachineStateLabel();
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1.5 text-xs",
        props.state === "error" ? "text-destructive" : "text-muted-foreground",
        props.className,
      )}
    >
      <span aria-hidden className={cn("size-1.5 rounded-full", DOT[props.state])} />
      {label(props.state)}
    </span>
  );
}

/** The same for a VM: green while it runs, grey while it does not. */
export function VmStatusText(props: { readonly state: MachineVmState }) {
  const label = useVmStateLabel();
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1.5 text-xs",
        props.state === "crashed" ? "text-destructive" : "text-muted-foreground",
      )}
    >
      <span
        aria-hidden
        className={cn(
          "size-1.5 rounded-full",
          props.state === "running"
            ? DOT.online
            : props.state === "crashed"
              ? DOT.error
              : props.state === "unknown"
                ? DOT.unknown
                : DOT.offline,
        )}
      />
      {label(props.state)}
    </span>
  );
}
