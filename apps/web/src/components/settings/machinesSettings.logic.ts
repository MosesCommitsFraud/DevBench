import {
  type MachineActivity,
  type MachineAgentAccess,
  MachineConfig,
  type MachineGuestOs,
  type MachineStatus,
  type MachineVmDisplayMode,
  type SettingsSecretValue,
} from "@devbench/contracts";
import * as Cause from "effect/Cause";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

/** Every field as typed, so a half-written port or address stays in the form until it is valid. */
export interface MachineVmDraft {
  /** Tells rows apart while a new VM has no id yet. */
  readonly key: string;
  readonly id: string;
  readonly label: string;
  readonly domain: string;
  readonly guestOs: MachineGuestOs | "";
  readonly address: string;
  readonly sshUser: string;
  readonly sshPort: string;
  readonly identityFile: string;
  readonly displayMode: MachineVmDisplayMode | "";
  readonly displayHost: string;
  readonly displayPort: string;
  /** What Save sends: the saved password as the server sent it (redacted), a new one, or none. */
  readonly displayPassword: DisplayPasswordDraft;
  /** The saved password, so emptying the field brings it back instead of clearing it. */
  readonly savedDisplayPassword: SettingsSecretValue;
}

export type DisplayPasswordDraft =
  | { readonly kind: "saved" }
  | { readonly kind: "new"; readonly value: SettingsSecretValue }
  | { readonly kind: "none" };

export type MachineDraftTextKey = {
  [K in keyof MachineDraft]: MachineDraft[K] extends string ? K : never;
}[keyof MachineDraft];

const passwordOf = (draft: DisplayPasswordDraft, saved: SettingsSecretValue) =>
  draft.kind === "saved" ? saved : draft.kind === "new" ? draft.value : "";

export type MachineVmDraftTextKey = Exclude<
  keyof MachineVmDraft,
  "key" | "guestOs" | "displayMode" | "displayPassword" | "savedDisplayPassword"
>;

/** A local model as typed; the id is made from its name when it has none yet. */
export interface MachineLocalModelDraft {
  readonly key: string;
  readonly id: string;
  readonly label: string;
  readonly startCommand: string;
  readonly stopCommand: string;
  readonly port: string;
  readonly healthPath: string;
}

export type MachineLocalModelDraftTextKey = Exclude<keyof MachineLocalModelDraft, "key" | "id">;

export interface MachineDraft {
  readonly id: string;
  readonly label: string;
  readonly target: string;
  readonly port: string;
  readonly identityFile: string;
  readonly jumpHost: string;
  readonly mac: string;
  readonly broadcast: string;
  readonly wakePort: string;
  readonly libvirtUri: string;
  /** Empty finds the VNC server on the machine. */
  readonly desktopPort: string;
  readonly desktopHost: string;
  readonly desktopPassword: DisplayPasswordDraft;
  readonly savedDesktopPassword: SettingsSecretValue;
  readonly vms: ReadonlyArray<MachineVmDraft>;
  readonly localModels: ReadonlyArray<MachineLocalModelDraft>;
  readonly agentAccess: MachineAgentAccess;
}

export const newVmDraft = (key: string): MachineVmDraft => ({
  key,
  id: "",
  label: "",
  domain: "",
  guestOs: "",
  address: "",
  sshUser: "",
  sshPort: "",
  identityFile: "",
  displayMode: "",
  displayHost: "",
  displayPort: "",
  displayPassword: { kind: "none" },
  savedDisplayPassword: "",
});

export const newLocalModelDraft = (key: string): MachineLocalModelDraft => ({
  key,
  id: "",
  label: "",
  startCommand: "",
  stopCommand: "",
  port: "",
  healthPath: "",
});

export const newMachineDraft = (): MachineDraft => ({
  id: "",
  label: "",
  target: "",
  port: "",
  identityFile: "",
  jumpHost: "",
  mac: "",
  broadcast: "",
  wakePort: "",
  libvirtUri: "",
  desktopPort: "",
  desktopHost: "",
  desktopPassword: { kind: "none" },
  savedDesktopPassword: "",
  vms: [],
  localModels: [],
  agentAccess: { see: false, exec: false, power: false, control: false },
});

const text = (value: string | number | undefined) => (value === undefined ? "" : String(value));

export function machineDraft(machine: MachineConfig): MachineDraft {
  return {
    id: machine.id,
    label: machine.label,
    target: machine.ssh.target,
    port: text(machine.ssh.port),
    identityFile: text(machine.ssh.identityFile),
    jumpHost: text(machine.ssh.jumpHost),
    mac: text(machine.wakeOnLan?.mac),
    broadcast: text(machine.wakeOnLan?.broadcast),
    wakePort: text(machine.wakeOnLan?.port),
    libvirtUri: text(machine.libvirtUri),
    desktopPort: text(machine.display?.port),
    desktopHost: text(machine.display?.host),
    desktopPassword: machine.display?.password ? { kind: "saved" } : { kind: "none" },
    savedDesktopPassword: machine.display?.password ?? "",
    vms: machine.vms.map((vm) => ({
      key: vm.id,
      id: vm.id,
      label: vm.label,
      domain: vm.domain,
      guestOs: vm.guest?.os ?? "",
      address: text(vm.guest?.address),
      sshUser: text(vm.guest?.sshUser),
      sshPort: text(vm.guest?.sshPort),
      identityFile: text(vm.guest?.identityFile),
      displayMode: vm.display?.mode ?? "",
      displayHost: text(vm.display?.host),
      displayPort: text(vm.display?.port),
      displayPassword: vm.display?.password ? { kind: "saved" } : { kind: "none" },
      savedDisplayPassword: vm.display?.password ?? "",
    })),
    localModels: (machine.localModels ?? []).map((model) => ({
      key: model.id,
      id: model.id,
      label: model.label,
      startCommand: model.startCommand,
      stopCommand: model.stopCommand,
      port: text(model.port),
      healthPath: text(model.healthPath),
    })),
    agentAccess: machine.agentAccess,
  };
}

/** A readable id from `name` that none of `taken` has, such as `home-server-2`. */
export function uniqueId(name: string, taken: ReadonlyArray<string>, fallback: string): string {
  const base =
    name
      .normalize("NFKD")
      .replace(/[̀-ͯ]/g, "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 56) || fallback;
  let id = base;
  for (let suffix = 2; taken.includes(id); suffix++) id = `${base}-${suffix}`;
  return id;
}

const optional = <K extends string, V>(key: K, value: V | undefined) =>
  (value === undefined ? {} : { [key]: value }) as { readonly [P in K]?: V };

const trimmed = (value: string) => {
  const result = value.trim();
  return result === "" ? undefined : result;
};

// A field that is not a number is passed on as text so the schema names it in its message.
const port = (value: string) => {
  const result = trimmed(value);
  return result === undefined ? undefined : /^\d+$/.test(result) ? Number(result) : result;
};

function vmInput(draft: MachineVmDraft, taken: ReadonlyArray<string>) {
  const label = draft.label.trim() || draft.domain.trim();
  return {
    id: draft.id || uniqueId(label, taken, "vm"),
    label,
    domain: draft.domain,
    ...(draft.guestOs === ""
      ? {}
      : {
          guest: {
            os: draft.guestOs,
            ...optional("address", trimmed(draft.address)),
            ...optional("sshUser", trimmed(draft.sshUser)),
            ...optional("sshPort", port(draft.sshPort)),
            ...optional("identityFile", trimmed(draft.identityFile)),
          },
        }),
    ...(draft.displayMode === ""
      ? {}
      : {
          display: {
            mode: draft.displayMode,
            ...optional("host", trimmed(draft.displayHost)),
            ...optional("port", port(draft.displayPort)),
            password: passwordOf(draft.displayPassword, draft.savedDisplayPassword),
          },
        }),
  };
}

function localModelInput(draft: MachineLocalModelDraft, taken: ReadonlyArray<string>) {
  const label = draft.label.trim();
  return {
    id: draft.id || uniqueId(label, taken, "model"),
    label,
    startCommand: draft.startCommand,
    stopCommand: draft.stopCommand,
    ...optional("port", port(draft.port)),
    ...optional("healthPath", trimmed(draft.healthPath)),
  };
}

const decodeMachine = Schema.decodeUnknownExit(MachineConfig);

export type MachineDraftResult =
  | { readonly ok: true; readonly machine: MachineConfig }
  | { readonly ok: false; readonly message: string };

/** The machine a draft describes; `takenIds` are the other machines' ids. */
export function machineFromDraft(
  draft: MachineDraft,
  takenIds: ReadonlyArray<string>,
): MachineDraftResult {
  const label = draft.label.trim() || draft.target.trim();
  const vmIds: Array<string> = [];
  const vms = draft.vms.map((vm) => {
    const input = vmInput(vm, vmIds);
    vmIds.push(input.id);
    return input;
  });
  const modelIds: Array<string> = [];
  const localModels = draft.localModels.map((model) => {
    const input = localModelInput(model, modelIds);
    modelIds.push(input.id);
    return input;
  });
  const mac = trimmed(draft.mac);
  const exit = decodeMachine({
    id: draft.id || uniqueId(label, takenIds, "machine"),
    label,
    ssh: {
      target: draft.target,
      ...optional("port", port(draft.port)),
      ...optional("identityFile", trimmed(draft.identityFile)),
      ...optional("jumpHost", trimmed(draft.jumpHost)),
    },
    ...(mac === undefined
      ? {}
      : {
          wakeOnLan: {
            mac,
            ...optional("broadcast", trimmed(draft.broadcast)),
            ...optional("port", port(draft.wakePort)),
          },
        }),
    ...optional("libvirtUri", trimmed(draft.libvirtUri)),
    ...(trimmed(draft.desktopPort) === undefined &&
    trimmed(draft.desktopHost) === undefined &&
    !passwordOf(draft.desktopPassword, draft.savedDesktopPassword)
      ? {}
      : {
          display: {
            ...optional("host", trimmed(draft.desktopHost)),
            ...optional("port", port(draft.desktopPort)),
            password: passwordOf(draft.desktopPassword, draft.savedDesktopPassword),
          },
        }),
    vms,
    agentAccess: draft.agentAccess,
    ...(localModels.length === 0 ? {} : { localModels }),
  });
  if (Exit.isSuccess(exit)) return { ok: true, machine: exit.value };
  const error = Option.getOrUndefined(Cause.findErrorOption(exit.cause));
  return { ok: false, message: error?.message ?? String(Cause.squash(exit.cause)) };
}

/** The VMs a check found that the draft does not list yet, ready to add. */
export function foundVmDrafts(
  draft: MachineDraft,
  status: MachineStatus,
): ReadonlyArray<MachineVmDraft> {
  const listed = new Set(draft.vms.map((vm) => vm.domain.trim()));
  return status.vms
    .filter((vm) => !listed.has(vm.domain))
    .map((vm) => ({ ...newVmDraft(vm.domain), label: vm.domain, domain: vm.domain }));
}

/** Replaces the machine with `machine.id`, or adds it at the end. */
export function upsertMachine(
  machines: ReadonlyArray<MachineConfig>,
  machine: MachineConfig,
): ReadonlyArray<MachineConfig> {
  return machines.some((candidate) => candidate.id === machine.id)
    ? machines.map((candidate) => (candidate.id === machine.id ? machine : candidate))
    : [...machines, machine];
}

export type MachineState = MachineActivity | "online" | "asleep" | "offline" | "error" | "unknown";

/** Asleep only where Wake-on-LAN can wake it; otherwise an unanswered machine is just offline. */
export function machineState(
  status: MachineStatus | null | undefined,
  wakeOnLan: boolean,
  activity?: MachineActivity | undefined,
): MachineState {
  if (activity !== undefined) return activity;
  if (status === null || status === undefined) return "unknown";
  if (status.reachability === "online") return "online";
  if (status.reachability === "error") return "error";
  return wakeOnLan ? "asleep" : "offline";
}
