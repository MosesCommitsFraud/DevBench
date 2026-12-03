import { AuthSettingsWriteScope, type MachineConfig } from "@devbench/contracts";
import { T, useGT } from "gt-react";
import { PlusIcon } from "lucide-react";
import { useState } from "react";

import { serverEnvironment } from "../../state/server";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { MachineDisplayDialog, type MachineDisplayTarget } from "../machines/MachineDisplayDialog";
import { MachineOverview } from "../machines/MachineOverview";
import { commandFailureMessage, useMachines } from "../machines/useMachines";
import { Button } from "../ui/button";
import { MenuItem } from "../ui/menu";
import { toastManager } from "../ui/toast";
import { MachineEditor } from "./MachineEditor";
import {
  type MachineDraft,
  machineDraft,
  newMachineDraft,
  upsertMachine,
} from "./machinesSettings.logic";
import { useSettingsScope } from "./SettingsScopeContext";
import { SettingsPageContainer, SettingsSection } from "./settingsLayout";

const EMPTY: ReadonlyArray<MachineConfig> = [];

export function MachinesSettingsPanel() {
  return (
    <SettingsPageContainer>
      <MachinesSettings />
    </SettingsPageContainer>
  );
}

function MachinesSettings() {
  const gt = useGT();
  const { scope, environment } = useSettingsScope();
  const connected =
    environment?.connection.phase === "connected" && environment.serverConfig !== null;
  const environmentId = connected ? environment.environmentId : null;
  const machines = (connected ? environment.serverConfig?.settings.machines : undefined) ?? EMPTY;
  const canWrite = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const projectScope = scope.kind === "project" || scope.kind === "checkout";
  const update = useAtomCommand(serverEnvironment.updateSettings, { reportFailure: false });
  const live = useMachines(
    environmentId,
    machines.map((machine) => machine.id),
  );
  const [editing, setEditing] = useState<{ draft: MachineDraft; isNew: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [viewing, setViewing] = useState<MachineDisplayTarget | null>(null);
  const disabled = environmentId === null || projectScope || !canWrite || busy;

  const write = async (next: ReadonlyArray<MachineConfig>, failedTitle: string) => {
    if (environmentId === null) return false;
    setBusy(true);
    const outcome = await update({ environmentId, input: { patch: { machines: next } } });
    setBusy(false);
    if (outcome._tag === "Success") return true;
    toastManager.add({
      type: "error",
      title: failedTitle,
      description: commandFailureMessage(outcome),
    });
    return false;
  };

  return (
    <SettingsSection
      id="machines"
      title={gt("Machines")}
      headerAction={
        <Button
          size="sm"
          variant="outline"
          disabled={disabled || editing !== null}
          onClick={() => setEditing({ draft: newMachineDraft(), isNew: true })}
        >
          <PlusIcon className="size-3.5" /> <T>Add machine</T>
        </Button>
      }
    >
      {machines.length === 0 ? (
        <p className="px-3 py-3 text-sm text-muted-foreground sm:px-4">
          <T>
            Add a server DevBench can wake, check and run its VMs on, for you and, if you allow it,
            for agents.
          </T>
        </p>
      ) : null}
      {machines.map((machine) => {
        const access = [
          machine.agentAccess.see ? gt("see") : null,
          machine.agentAccess.exec ? gt("run commands") : null,
          machine.agentAccess.power ? gt("power") : null,
          machine.agentAccess.control ? gt("mouse and keyboard") : null,
        ].filter((entry) => entry !== null);
        return environmentId === null ? null : (
          <div
            key={machine.id}
            className="border-t border-border/60 px-3 py-3 first:border-t-0 sm:px-4"
          >
            <MachineOverview
              environmentId={environmentId}
              machine={machine}
              live={live}
              onView={setViewing}
              description={[
                machine.ssh.target,
                access.length === 0
                  ? gt("Agents: no access")
                  : gt("Agents: {permissions}", { permissions: access.join(", ") }),
              ].join(" · ")}
              actions={
                <Button
                  size="xs"
                  variant="outline"
                  disabled={disabled || editing !== null}
                  onClick={() => setEditing({ draft: machineDraft(machine), isNew: false })}
                >
                  <T>Edit</T>
                </Button>
              }
              menuItems={
                <MenuItem
                  variant="destructive"
                  disabled={disabled}
                  onClick={() =>
                    void write(
                      machines.filter((candidate) => candidate.id !== machine.id),
                      gt("Machine not removed"),
                    )
                  }
                >
                  {gt("Remove", { $context: "verb, removes a machine from settings" })}
                </MenuItem>
              }
            />
          </div>
        );
      })}
      {editing !== null && environmentId !== null ? (
        <MachineEditor
          environmentId={environmentId}
          draft={editing.draft}
          isNew={editing.isNew}
          takenIds={machines.map((machine) => machine.id).filter((id) => id !== editing.draft.id)}
          busy={busy}
          onClose={() => setEditing(null)}
          onSave={(machine) =>
            void write(upsertMachine(machines, machine), gt("Machine not saved")).then((saved) => {
              if (saved) setEditing(null);
            })
          }
        />
      ) : null}
      <MachineDisplayDialog target={viewing} onClose={() => setViewing(null)} />
    </SettingsSection>
  );
}
