import type { EnvironmentId, MachineVmAction } from "@devbench/contracts";
import { thrownErrorMessage } from "@devbench/client-runtime/errors";
import { squashAtomCommandFailure } from "@devbench/client-runtime/state/runtime";
import { useGT, useMessages } from "gt-react";
import { useState } from "react";

import { m as resolveNow } from "../../i18n/messages";
import { machineEnvironment, machineList } from "../../state/machines";
import { useEnvironmentQuery } from "../../state/query";
import { useAtomCommand } from "../../state/use-atom-command";
import { toastManager } from "../ui/toast";

/** What a failed machine command says went wrong. */
export function commandFailureMessage(
  outcome: Parameters<typeof squashAtomCommandFailure>[0],
): string {
  const error = squashAtomCommandFailure(outcome);
  return error instanceof Error
    ? (thrownErrorMessage(error, resolveNow) ?? error.message)
    : String(error);
}

/**
 * An environment's machines with their last status, and the user's actions on them. Each action
 * refreshes the list when it ends; `busy` holds what is running, as `machine` or `machine/vm`.
 */
export function useMachines(environmentId: EnvironmentId | null) {
  const gt = useGT();
  const resolve = useMessages();
  const query = useEnvironmentQuery(
    environmentId === null ? null : machineList({ environmentId, input: {} }),
    resolve,
  );
  const status = useAtomCommand(machineEnvironment.status, { reportFailure: false });
  const wake = useAtomCommand(machineEnvironment.wake, { reportFailure: false });
  const vmAction = useAtomCommand(machineEnvironment.vmAction, { reportFailure: false });
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  // A promise chain instead of try/finally, which the React Compiler cannot compile.
  const track = <T>(key: string, run: () => Promise<T>): Promise<T> => {
    setBusy((current) => new Set(current).add(key));
    const settle = () => {
      setBusy((current) => {
        const next = new Set(current);
        next.delete(key);
        return next;
      });
      query.refresh();
    };
    return run().then(
      (value) => {
        settle();
        return value;
      },
      (error: unknown) => {
        settle();
        throw error;
      },
    );
  };
  const fail = (title: string, outcome: Parameters<typeof squashAtomCommandFailure>[0]) =>
    toastManager.add({
      type: "error",
      title,
      description: commandFailureMessage(outcome),
    });

  const checkAll = (machineIds: ReadonlyArray<string>) => {
    if (environmentId === null) return;
    for (const machineId of machineIds) {
      if (busy.has(machineId)) continue;
      void track(machineId, () => status({ environmentId, input: { machineId } }));
    }
  };

  const wakeMachine = (machineId: string, label: string) => {
    if (environmentId === null) return;
    void track(machineId, async () => {
      const outcome = await wake({ environmentId, input: { machineId, waitSecs: 180 } });
      if (outcome._tag === "Failure")
        return fail(gt("{machine} did not wake", { machine: label }), outcome);
      if (!outcome.value.online) {
        toastManager.add({
          type: "warning",
          title: gt("{machine} did not answer yet", { machine: label }),
          description: gt(
            "The Wake-on-LAN packet went out, but SSH did not answer within 3 minutes. Check that Wake-on-LAN is on in its firmware and network card.",
          ),
        });
      }
    });
  };

  const powerVm = (
    machineId: string,
    vm: { readonly id: string; readonly label: string },
    action: MachineVmAction,
  ) => {
    if (environmentId === null) return;
    void track(`${machineId}/${vm.id}`, async () => {
      const outcome = await vmAction({ environmentId, input: { machineId, vmId: vm.id, action } });
      if (outcome._tag === "Failure") {
        fail(
          action === "start"
            ? gt("{vm} did not start", { vm: vm.label })
            : gt("{vm} did not shut down", { vm: vm.label }),
          outcome,
        );
      }
    });
  };

  return {
    machines: query.data?.machines ?? [],
    loaded: query.data !== null,
    error: query.error,
    busy,
    checkAll,
    wakeMachine,
    powerVm,
  };
}
