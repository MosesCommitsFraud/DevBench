import {
  type EnvironmentId,
  isSecretReference,
  type MachineConfig,
  type MachineGuestOs,
  type MachineStatus,
  type MachineVmDisplayMode,
  type SettingsSecretValue,
} from "@devbench/contracts";
import { T, useGT } from "gt-react";
import { PlusIcon, XIcon } from "lucide-react";
import { useState, type ReactNode } from "react";

import { machineEnvironment } from "../../state/machines";
import { useAtomCommand } from "../../state/use-atom-command";
import { MachineStatusText } from "../machines/MachineStatusText";
import { commandFailureMessage } from "../machines/useMachines";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { randomUUID } from "../../lib/utils";
import { type SecretSource, SecretSourceInput, useSecretSources } from "./SecretSourceInput";
import {
  type DisplayPasswordDraft,
  type MachineDraft,
  type MachineLocalModelDraft,
  type MachineLocalModelDraftTextKey,
  type MachineDraftTextKey,
  type MachineVmDraft,
  type MachineVmDraftTextKey,
  foundVmDrafts,
  machineFromDraft,
  machineState,
  newLocalModelDraft,
  newVmDraft,
} from "./machinesSettings.logic";

type Check =
  | { readonly status: "pending" }
  | { readonly status: "done"; readonly result: MachineStatus }
  | { readonly status: "failed"; readonly error: string };

export function MachineEditor(props: {
  readonly environmentId: EnvironmentId;
  readonly draft: MachineDraft;
  readonly isNew: boolean;
  readonly takenIds: ReadonlyArray<string>;
  readonly busy: boolean;
  readonly onSave: (machine: MachineConfig) => void;
  readonly onClose: () => void;
}) {
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !props.busy) props.onClose();
      }}
    >
      {/* The form owns the draft so a keystroke re-renders it, not the dialog chrome. */}
      <DialogPopup showCloseButton={!props.busy} className="max-w-xl">
        <MachineEditorForm {...props} />
      </DialogPopup>
    </Dialog>
  );
}

function Field(props: { readonly label: ReactNode; readonly children: ReactNode }) {
  return (
    <label className="block min-w-0 space-y-1.5 text-sm">
      <span>{props.label}</span>
      {props.children}
    </label>
  );
}

function MachineEditorForm(props: {
  readonly environmentId: EnvironmentId;
  readonly draft: MachineDraft;
  readonly isNew: boolean;
  readonly takenIds: ReadonlyArray<string>;
  readonly busy: boolean;
  readonly onSave: (machine: MachineConfig) => void;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const secretSources = useSecretSources(props.environmentId);
  const [draft, setDraft] = useState(props.draft);
  const [check, setCheck] = useState<Check | null>(null);
  const test = useAtomCommand(machineEnvironment.testConnection, { reportFailure: false });
  const result = machineFromDraft(draft, props.takenIds);
  const set = <K extends keyof MachineDraft>(key: K, value: MachineDraft[K]) => {
    setDraft((current) => ({ ...current, [key]: value }));
    setCheck(null);
  };
  const setVm = (index: number, patch: Partial<MachineVmDraft>) =>
    set(
      "vms",
      draft.vms.map((vm, at) => (at === index ? { ...vm, ...patch } : vm)),
    );
  const setModel = (index: number, patch: Partial<MachineLocalModelDraft>) =>
    set(
      "localModels",
      draft.localModels.map((model, at) => (at === index ? { ...model, ...patch } : model)),
    );
  const input = (key: MachineDraftTextKey, placeholder?: string) => (
    <Input
      value={draft[key]}
      disabled={props.busy}
      placeholder={placeholder}
      onChange={(event) => set(key, event.target.value)}
    />
  );
  const runTest = async () => {
    if (!result.ok) return;
    setCheck({ status: "pending" });
    const outcome = await test({ environmentId: props.environmentId, input: result.machine });
    setCheck(
      outcome._tag === "Success"
        ? { status: "done", result: outcome.value }
        : { status: "failed", error: commandFailureMessage(outcome) },
    );
  };
  const foundVms = check?.status === "done" ? foundVmDrafts(draft, check.result) : [];
  // Adding one keeps the check, so the next one found can be added too.
  const addFoundVm = (vm: MachineVmDraft) =>
    setDraft((current) => ({ ...current, vms: [...current.vms, vm] }));
  const touched = draft.target.trim() !== "";

  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (result.ok && !props.busy) props.onSave(result.machine);
      }}
    >
      <DialogHeader>
        <DialogTitle>{props.isNew ? gt("Add machine") : gt("Edit machine")}</DialogTitle>
        <DialogDescription>
          <T>
            A server DevBench reaches over SSH from this environment, with the VMs it runs. SSH must
            log in with a key, without a password prompt.
          </T>
        </DialogDescription>
      </DialogHeader>
      <DialogPanel>
        <div className="grid grid-cols-2 gap-3">
          <Field label={<T>Name</T>}>{input("label", gt("Home server"))}</Field>
          <Field label={<T>SSH target</T>}>{input("target", gt("user@host or SSH alias"))}</Field>
        </div>
        <details
          open={
            props.draft.port !== "" ||
            props.draft.identityFile !== "" ||
            props.draft.jumpHost !== "" ||
            undefined
          }
          className="text-sm"
        >
          <summary className="cursor-pointer text-muted-foreground">
            <T>SSH options</T>
          </summary>
          <div className="mt-3 grid grid-cols-[minmax(0,1fr)_7rem] gap-3">
            <Field label={<T>Identity file</T>}>
              {input("identityFile", gt("SSH config default"))}
            </Field>
            <Field label={<T>Port</T>}>
              {input("port", gt("Default", { $context: "uses the default SSH port" }))}
            </Field>
            <Field label={<T>Jump host</T>}>{input("jumpHost", gt("None"))}</Field>
          </div>
        </details>

        <fieldset className="space-y-3">
          <legend className="text-sm font-medium">
            <T>Wake-on-LAN</T>
          </legend>
          <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_5rem] gap-3">
            <Field label={<T>MAC address</T>}>{input("mac", "00:00:5E:00:53:01")}</Field>
            <Field label={<T>Broadcast address</T>}>{input("broadcast", "255.255.255.255")}</Field>
            <Field label={<T>Port</T>}>{input("wakePort", "9")}</Field>
          </div>
          <p className="text-xs text-muted-foreground">
            <T>
              Optional. The packet goes out from the machine running this environment, so it must be
              on the server's network.
            </T>
          </p>
        </fieldset>

        <fieldset className="space-y-3">
          <legend className="text-sm font-medium">
            <T>Desktop</T>
          </legend>
          <div className="grid grid-cols-[minmax(0,1fr)_7rem] gap-3">
            <Field label={<T>VNC host</T>}>{input("desktopHost", "127.0.0.1")}</Field>
            <Field label={<T>Port</T>}>{input("desktopPort", gt("Auto"))}</Field>
          </div>
          <PasswordField
            environmentId={props.environmentId}
            secretSources={secretSources}
            busy={props.busy}
            draft={draft.desktopPassword}
            saved={draft.savedDesktopPassword}
            onChange={(desktopPassword) => set("desktopPassword", desktopPassword)}
          />
          <p className="text-xs text-muted-foreground">
            <T>
              The server's own desktop. DevBench finds a VNC server running on it by itself. Enter
              its port to choose one, or a password if it has one.
            </T>
          </p>
        </fieldset>

        <fieldset className="space-y-3">
          <legend className="text-sm font-medium">
            <T>Virtual machines</T>
          </legend>
          <Field label={<T>libvirt URI</T>}>{input("libvirtUri", "qemu:///system")}</Field>
          {draft.vms.map((vm, index) => (
            <VmFields
              key={vm.key}
              vm={vm}
              environmentId={props.environmentId}
              secretSources={secretSources}
              busy={props.busy}
              onChange={(patch) => setVm(index, patch)}
              onRemove={() =>
                set(
                  "vms",
                  draft.vms.filter((_, at) => at !== index),
                )
              }
            />
          ))}
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={props.busy}
            onClick={() => set("vms", [...draft.vms, newVmDraft(randomUUID())])}
          >
            <PlusIcon className="size-3.5" /> <T>Add VM</T>
          </Button>
        </fieldset>

        <fieldset className="space-y-3">
          <legend className="text-sm font-medium">
            <T>Local models</T>
          </legend>
          <p className="text-xs text-muted-foreground">
            <T>
              Model servers with an OpenAI-compatible API on this server. A VM that passes the GPU
              through and a model never run at once: starting such a VM stops the model first.
            </T>
          </p>
          {draft.localModels.map((model, index) => (
            <LocalModelFields
              key={model.key}
              model={model}
              busy={props.busy}
              onChange={(patch) => setModel(index, patch)}
              onRemove={() =>
                set(
                  "localModels",
                  draft.localModels.filter((_, at) => at !== index),
                )
              }
            />
          ))}
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={props.busy}
            onClick={() =>
              set("localModels", [...draft.localModels, newLocalModelDraft(randomUUID())])
            }
          >
            <PlusIcon className="size-3.5" /> <T>Add model</T>
          </Button>
        </fieldset>

        <fieldset className="space-y-2">
          <legend className="text-sm font-medium">
            <T>Agent access</T>
          </legend>
          <p className="text-xs text-muted-foreground">
            <T>
              Off by default. Agents in this environment get the machine tools in their next session
              once any of these is on.
            </T>
          </p>
          <AccessSwitch
            checked={draft.agentAccess.see}
            disabled={props.busy}
            title={<T>See it</T>}
            description={<T>List it, read its status and take screenshots of it and its VMs.</T>}
            onChange={(see) => set("agentAccess", { ...draft.agentAccess, see })}
          />
          <AccessSwitch
            checked={draft.agentAccess.exec}
            disabled={props.busy}
            title={<T>Run commands</T>}
            description={<T>Run shell commands on it and inside its VMs, as its SSH user.</T>}
            onChange={(exec) => set("agentAccess", { ...draft.agentAccess, exec })}
          />
          <AccessSwitch
            checked={draft.agentAccess.power}
            disabled={props.busy}
            title={<T>Power it on and off</T>}
            description={
              <T>
                Wake it, start its VMs and start or stop its local models. You approve each
                shutdown, restart and force off.
              </T>
            }
            onChange={(power) => set("agentAccess", { ...draft.agentAccess, power })}
          />
          <AccessSwitch
            checked={draft.agentAccess.control}
            disabled={props.busy}
            title={<T>Use mouse and keyboard</T>}
            description={
              <T>
                Click, type and press keys on its screen and its VMs' screens. You can take control
                in the viewer at any time. Screenshots after acting also need See it.
              </T>
            }
            onChange={(control) => set("agentAccess", { ...draft.agentAccess, control })}
          />
        </fieldset>

        <div className="flex items-center justify-between gap-3 rounded-lg border border-border/60 px-3 py-2.5">
          <div role="status" className="min-w-0 text-xs text-muted-foreground">
            {check === null ? (
              touched && !result.ok ? (
                <span className="text-destructive">{result.message}</span>
              ) : (
                <T>Check access before saving</T>
              )
            ) : check.status === "pending" ? (
              <T>Checking…</T>
            ) : check.status === "failed" ? (
              <span className="text-destructive">{check.error}</span>
            ) : (
              <CheckResult status={check.result} wakeOnLan={draft.mac.trim() !== ""} />
            )}
          </div>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={props.busy || !result.ok || check?.status === "pending"}
            onClick={() => void runTest()}
          >
            {check?.status === "pending" ? <Spinner size="xs" /> : null} <T>Test connection</T>
          </Button>
        </div>
        {foundVms.length > 0 ? (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <T>VMs found on it:</T>
            {foundVms.map((vm) => (
              <Button
                key={vm.key}
                type="button"
                size="xs"
                variant="outline"
                disabled={props.busy}
                onClick={() => addFoundVm(vm)}
              >
                <PlusIcon /> {vm.label}
              </Button>
            ))}
          </div>
        ) : null}
      </DialogPanel>
      <DialogFooter>
        <Button type="button" variant="ghost" disabled={props.busy} onClick={props.onClose}>
          <T>Cancel</T>
        </Button>
        <Button type="submit" disabled={props.busy || !result.ok}>
          {props.busy ? <Spinner size="xs" /> : null} <T>Save machine</T>
        </Button>
      </DialogFooter>
    </form>
  );
}

function CheckResult(props: { readonly status: MachineStatus; readonly wakeOnLan: boolean }) {
  const gt = useGT();
  const state = machineState(props.status, props.wakeOnLan);
  const detail =
    props.status.reachability !== "online"
      ? props.status.reason
      : props.status.libvirt?.available === false
        ? gt("{os}. libvirt: {reason}", {
            os: props.status.host?.os ?? "",
            reason: props.status.libvirt.reason ?? "",
          })
        : gt("{os}, {count, plural, one {{count} VM} other {{count} VMs}}", {
            os: props.status.host?.os ?? "",
            count: props.status.vms.length,
          });
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-x-2">
      <MachineStatusText state={state} />
      {detail ? <span className="min-w-0 break-words">{detail}</span> : null}
    </span>
  );
}

function AccessSwitch(props: {
  readonly checked: boolean;
  readonly disabled: boolean;
  readonly title: ReactNode;
  readonly description: ReactNode;
  readonly onChange: (checked: boolean) => void;
}) {
  return (
    <label className="flex items-start justify-between gap-4 py-1">
      <span className="min-w-0">
        <span className="block text-sm">{props.title}</span>
        <span className="block text-xs text-muted-foreground">{props.description}</span>
      </span>
      <Switch
        checked={props.checked}
        disabled={props.disabled}
        onCheckedChange={(checked) => props.onChange(Boolean(checked))}
      />
    </label>
  );
}

function LocalModelFields(props: {
  readonly model: MachineLocalModelDraft;
  readonly busy: boolean;
  readonly onChange: (patch: Partial<MachineLocalModelDraft>) => void;
  readonly onRemove: () => void;
}) {
  const gt = useGT();
  const text = (key: MachineLocalModelDraftTextKey, placeholder?: string) => (
    <Input
      value={props.model[key]}
      disabled={props.busy}
      placeholder={placeholder}
      onChange={(event) => props.onChange({ [key]: event.target.value })}
    />
  );
  return (
    <div className="space-y-3 rounded-lg border border-border/60 p-3">
      <div className="grid grid-cols-[minmax(0,1fr)_5rem_minmax(0,8rem)_auto] items-end gap-3">
        <Field label={<T>Name</T>}>{text("label", gt("Coding model"))}</Field>
        <Field label={<T>Port</T>}>{text("port", "8080")}</Field>
        <Field label={<T>Health path</T>}>{text("healthPath", "/v1/models")}</Field>
        <Button
          type="button"
          size="icon-sm"
          variant="ghost-muted"
          disabled={props.busy}
          aria-label={gt("Remove model")}
          onClick={props.onRemove}
        >
          <XIcon />
        </Button>
      </div>
      <Field label={<T>Start command</T>}>
        {text("startCommand", "systemctl --user start my-model")}
      </Field>
      <Field label={<T>Stop command</T>}>
        {text("stopCommand", "systemctl --user stop my-model")}
      </Field>
      <p className="text-xs text-muted-foreground">
        <T>
          Both run on the server over SSH. The start command may wait until the model answers; exit
          code 0 means it worked. DevBench finds the model running when its API answers on the port.
        </T>
      </p>
    </div>
  );
}

function VmFields(props: {
  readonly vm: MachineVmDraft;
  readonly environmentId: EnvironmentId;
  readonly secretSources: ReadonlyArray<SecretSource>;
  readonly busy: boolean;
  readonly onChange: (patch: Partial<MachineVmDraft>) => void;
  readonly onRemove: () => void;
}) {
  const gt = useGT();
  const { vm } = props;
  const guestLabels: Readonly<Record<MachineGuestOs | "", string>> = {
    "": gt("No guest access"),
    windows: gt("Windows guest"),
    linux: gt("Linux guest"),
  };
  const text = (key: MachineVmDraftTextKey, placeholder?: string) => (
    <Input
      value={vm[key]}
      disabled={props.busy}
      placeholder={placeholder}
      onChange={(event) => props.onChange({ [key]: event.target.value })}
    />
  );
  return (
    <div className="space-y-3 rounded-lg border border-border/60 p-3">
      <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-end gap-3">
        <Field label={<T>Name</T>}>{text("label", gt("Windows 11"))}</Field>
        <Field label={<T>libvirt domain</T>}>{text("domain", "win11")}</Field>
        <Button
          type="button"
          size="icon-sm"
          variant="ghost-muted"
          disabled={props.busy}
          aria-label={gt("Remove VM")}
          onClick={props.onRemove}
        >
          <XIcon />
        </Button>
      </div>
      <Select
        value={vm.guestOs}
        disabled={props.busy}
        onValueChange={(value) => props.onChange({ guestOs: value as MachineGuestOs | "" })}
      >
        <SelectTrigger size="sm" className="w-full sm:w-48" aria-label={gt("Guest access")}>
          <SelectValue>{guestLabels[vm.guestOs]}</SelectValue>
        </SelectTrigger>
        <SelectPopup alignItemWithTrigger={false}>
          {(["", "windows", "linux"] as const).map((os) => (
            <SelectItem key={os} value={os}>
              {guestLabels[os]}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
      {vm.guestOs === "" ? null : (
        <>
          <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_5rem] gap-3">
            <Field label={<T>Guest address</T>}>{text("address", gt("As libvirt reports"))}</Field>
            <Field label={<T>SSH user</T>}>{text("sshUser", gt("Same as SSH config"))}</Field>
            <Field label={<T>Port</T>}>{text("sshPort", "22")}</Field>
          </div>
          <Field label={<T>Identity file</T>}>
            {text("identityFile", gt("SSH config default"))}
          </Field>
          <p className="text-xs text-muted-foreground">
            {vm.guestOs === "windows" ? (
              <T>
                Commands reach the guest through the server, so the guest needs its OpenSSH server
                on. They run in cmd.exe; wrap PowerShell in powershell -Command.
              </T>
            ) : (
              <T>Commands reach the guest's SSH server through the server.</T>
            )}
          </p>
        </>
      )}
      <DisplayFields
        vm={vm}
        environmentId={props.environmentId}
        secretSources={props.secretSources}
        busy={props.busy}
        onChange={props.onChange}
      />
    </div>
  );
}

function DisplayFields(props: {
  readonly vm: MachineVmDraft;
  readonly environmentId: EnvironmentId;
  readonly secretSources: ReadonlyArray<SecretSource>;
  readonly busy: boolean;
  readonly onChange: (patch: Partial<MachineVmDraft>) => void;
}) {
  const gt = useGT();
  const { vm } = props;
  const modeLabels: Readonly<Record<MachineVmDisplayMode | "", string>> = {
    "": gt("Find automatically"),
    libvirt: gt("QEMU display (libvirt)"),
    guest: gt("VNC server in the guest"),
  };
  return (
    <>
      <Select
        value={vm.displayMode}
        disabled={props.busy}
        onValueChange={(value) =>
          props.onChange({ displayMode: value as MachineVmDisplayMode | "" })
        }
      >
        <SelectTrigger size="sm" className="w-full sm:w-56" aria-label={gt("Screen access")}>
          <SelectValue>{modeLabels[vm.displayMode]}</SelectValue>
        </SelectTrigger>
        <SelectPopup alignItemWithTrigger={false}>
          {(["", "libvirt", "guest"] as const).map((mode) => (
            <SelectItem key={mode} value={mode}>
              {modeLabels[mode]}
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
      {vm.displayMode === "" ? null : (
        <>
          <div className="grid grid-cols-[minmax(0,1fr)_5rem] gap-3">
            <Field label={<T>VNC host</T>}>
              <Input
                value={vm.displayHost}
                disabled={props.busy}
                placeholder={
                  vm.displayMode === "libvirt"
                    ? gt("As libvirt reports")
                    : gt("Through the guest's SSH")
                }
                onChange={(event) => props.onChange({ displayHost: event.target.value })}
              />
            </Field>
            <Field label={<T>Port</T>}>
              <Input
                value={vm.displayPort}
                disabled={props.busy}
                placeholder={vm.displayMode === "libvirt" ? gt("Auto") : "5900"}
                onChange={(event) => props.onChange({ displayPort: event.target.value })}
              />
            </Field>
          </div>
          <PasswordField
            environmentId={props.environmentId}
            secretSources={props.secretSources}
            busy={props.busy}
            draft={vm.displayPassword}
            saved={vm.savedDisplayPassword}
            onChange={(displayPassword) => props.onChange({ displayPassword })}
          />
          <p className="text-xs text-muted-foreground">
            {vm.displayMode === "libvirt" ? (
              <T>
                The VM's own screen, which libvirt shows over VNC on the server. DevBench reaches it
                through SSH, so it can listen on the server's loopback only.
              </T>
            ) : (
              <T>
                A VNC server running inside the guest. Without a host DevBench reaches it through
                the guest's SSH, so it can accept connections from the guest itself only.
              </T>
            )}
          </p>
        </>
      )}
    </>
  );
}

function PasswordField(props: {
  readonly environmentId: EnvironmentId;
  readonly secretSources: ReadonlyArray<SecretSource>;
  readonly busy: boolean;
  readonly draft: DisplayPasswordDraft;
  readonly saved: SettingsSecretValue;
  readonly onChange: (draft: DisplayPasswordDraft) => void;
}) {
  const gt = useGT();
  const { draft, saved } = props;
  return (
    <div className="space-y-1.5 text-sm">
      <span className="block">
        <T>VNC password</T>
      </span>
      <div className="flex items-center gap-2">
        <SecretSourceInput
          aria-label={gt("VNC password")}
          className="min-w-0 flex-1"
          configured={draft.kind === "saved" && typeof saved === "string"}
          value={
            draft.kind === "new"
              ? draft.value
              : draft.kind === "saved" && isSecretReference(saved)
                ? saved
                : ""
          }
          sources={props.secretSources}
          environmentId={props.environmentId}
          disabled={props.busy}
          placeholder={gt("None")}
          onSecretChange={(secret) =>
            props.onChange(secret ? { kind: "new", value: secret } : { kind: "none" })
          }
          onChange={(event) => {
            const value = event.target.value;
            // Emptying the field keeps the saved password; Clear removes it.
            props.onChange(
              value ? { kind: "new", value } : saved ? { kind: "saved" } : { kind: "none" },
            );
          }}
        />
        {draft.kind !== "none" ? (
          <Button
            type="button"
            size="icon-sm"
            variant="ghost-destructive"
            aria-label={gt("Clear VNC password")}
            disabled={props.busy}
            onClick={() => props.onChange({ kind: "none" })}
          >
            <XIcon />
          </Button>
        ) : null}
      </div>
    </div>
  );
}
